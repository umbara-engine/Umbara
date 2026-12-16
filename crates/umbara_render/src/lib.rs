//! Umbara's renderer, on wgpu: Vulkan where there is a Vulkan driver, Metal on Apple, and the
//! other APIs only as fallbacks (the device it gets decides).
//!
//! A **Forward+** renderer: a depth/normal/motion prepass, point and spot lights sorted into
//! clusters by a compute shader so each pixel only evaluates the lights near it, the Standard
//! (metallic/smoothness PBR) and Unlit materials, cascaded and atlas shadows (hard, soft or
//! PCSS), image-based ambient light and reflections from the sky and reflection probes,
//! ambient occlusion (GTAO or CORTAO) and screen-space reflections, all in HDR at an internal
//! resolution (the render scale), then brought to the output by bilinear filtering or
//! DittoSR, with temporal or post anti-aliasing (TAA, FXAA, SMAA), bloom, exposure, colour
//! grading and tonemapping. It draws into a [`Target`], an offscreen texture the editor shows
//! in its views and the player copies to its window ([`Renderer::present`]).

pub mod gpu;
pub mod hdr;
mod present;

mod ao;
mod arena;
mod atmosphere;
pub mod bvh;
mod cache;
mod contact;
mod cookies;
pub mod custom;
mod ddgi;
mod decal;
mod dittosr;
mod environment;
mod framegen;
pub mod gi;
mod godrays;
mod gpu_cull;
mod hwrt;
pub mod impostor;
mod indirect;
mod layers;
mod lens;
pub mod light_probes;
mod lighting;
pub mod lightmap;
mod meshlets;
mod noise;
mod objects;
mod occlusion;
pub mod occlusion_bake;
mod oit;
mod particles;
mod pathtrace;
mod planar;
mod post;
pub mod probes;
mod restir;
mod rtr;
mod rtshadow;
mod smaa;
mod ssgi;
mod ssr;
mod subsurface;
mod timer;
mod types;
mod util;
mod volumetric;

use std::sync::Arc;

use glam::{Mat4, Vec3, Vec4};
use umbara_assets::ImageData;
pub use wgpu;

pub use ddgi::RealtimeGi;
pub use gi::GiProbes;
pub use layers::{Anisotropy, Clearcoat, Layers, Sheen, Specular, Transmission};
pub use particles::particle_lifetime;
pub use types::{
    AmbientMode, AmbientOcclusion, AntiAliasing, Clear, DebugView, DrawItem, Environment, Fog,
    FogMode, Grading, Light, LightCookie, LightKind, LightShadow, Material, ParticleCollision,
    ParticleDraw, ParticleEmission, ParticleLook, ParticleSheet, ParticleSubEmitter, Post,
    PostEffect, Probe, Quality, Shading, ShadowFilter, Skinning, SkyMode, Surface, Texture,
    Tonemapper, Upscaler, View, Wind, WindSphere,
};
pub use types::{Clouds, DecalDraw, DrawStats, Lookup, PassStats, PlanarView, Ssgi, Subsurface};

use cache::Caches;
pub use lighting::Reach;
use lighting::{Bounds, Clusters, Shadows};
use post::{PostInput, PostPipelines, PostTextures};

/// The format of finished images: sRGB-encoded bytes (shaders write linear light through an
/// sRGB view).
/// The version of DittoSR, the temporal upscaler, built in.
pub const DITTOSR_VERSION: &str = "0.7.1";

pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// sRGB (as colour pickers give it) to linear light.
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear light to sRGB.
pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// The image a view is drawn into: the finished picture, and what each camera keeps between
/// frames (its history for temporal effects, its exposure).
pub struct Target {
    pub size: [u32; 2],
    /// Tells targets apart (for render textures).
    id: usize,
    color: wgpu::Texture,
    /// The image seen as sRGB: what passes write (encoding as they go).
    color_view: wgpu::TextureView,
    /// The same bytes seen as plain RGBA: what egui samples, as it wants sRGB-encoded bytes.
    display_view: wgpu::TextureView,
    views: Vec<Option<ViewTextures>>,
    /// Frame generation's state, made the first time a frame is generated for it.
    fg: Option<framegen::FrameGenState>,
    /// How long the GPU takes to draw into it (made on first use; `None` inside without
    /// timestamp queries).
    timer: Option<Option<timer::GpuTimer>>,
    /// What its latest frame (between `Renderer::begin_timing` and `end_timing`) asked the
    /// GPU to draw.
    stats: DrawStats,
    /// HDR output: the display's peak over paper white (see [`Target::set_hdr_headroom`]).
    hdr: Option<f32>,
}

impl Target {
    /// Draws it for an HDR display that shows up to `headroom` times paper white (`None`, or
    /// 1 or less: SDR). Its image stays the SDR picture, sRGB-encoded; its alpha holds how much
    /// brighter each pixel shows (`headroom` to the power of it), which presenting it to an
    /// HDR surface applies ([`Renderer::present_hdr`]).
    pub fn set_hdr_headroom(&mut self, headroom: Option<f32>) {
        self.hdr = headroom.filter(|h| *h > 1.0 && h.is_finite());
    }

    /// The headroom it's drawn for (HDR output), if any.
    pub fn hdr_headroom(&self) -> Option<f32> {
        self.hdr
    }

    /// Lets go of everything but its image (each view's depth, normals, effects' imagesâ€¦):
    /// for an image kept to be shown, not drawn into each frame (a thumbnail). Drawn into
    /// again, they're made again.
    pub fn keep_image_only(&mut self) {
        self.views.clear();
        self.fg = None;
    }

    /// Whether it holds its image alone ([`Target::keep_image_only`]).
    pub fn holds_image_only(&self) -> bool {
        self.views.is_empty() && self.fg.is_none()
    }

    /// What the latest frame drawn into it (between `Renderer::begin_timing` and
    /// `end_timing`) asked the GPU to draw: draws, state changes, triangles.
    pub fn draw_stats(&self) -> DrawStats {
        self.stats
    }

    /// The finished image as sRGB (`COLOR_FORMAT`): to draw more over it (the game's UI).
    pub fn srgb_view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    /// How long the GPU took, in milliseconds, to draw the latest measured frame into it
    /// (between `Renderer::begin_timing` and `end_timing`), when the GPU can tell.
    pub fn gpu_ms(&self) -> Option<f32> {
        self.timer.as_ref()?.as_ref()?.last_ms
    }

    /// That frame's passes and how long each took (in milliseconds; passes of several views
    /// summed by name), when the GPU can tell.
    pub fn gpu_passes(&self) -> &[(&'static str, f32)] {
        self.timer
            .as_ref()
            .and_then(Option::as_ref)
            .map_or(&[], |t| t.last_passes.as_slice())
    }

    /// How long the GPU took to generate the latest measured frame in between
    /// ([`Renderer::generate_frame`]), in milliseconds, and each of its passes, when the GPU
    /// can tell.
    pub fn frame_generation_gpu(&self) -> (Option<f32>, &[(&'static str, f32)]) {
        self.fg.as_ref().map_or((None, &[]), |f| f.gpu_times())
    }

    /// The `i`th image (0 the earliest) the latest frame made between it and the one before
    /// ([`Renderer::generate_frames_at`]), as [`Target::view`] shows the target's own; and a
    /// number that changes when the images do (made again: to show them again).
    pub fn generated_view(&self, i: usize) -> Option<(&wgpu::TextureView, u64)> {
        let fg = self.fg.as_ref()?;
        let (_, view, _) = fg.output(i)?;
        Some((view, fg.serial()))
    }

    /// How many images the latest frame made between it and the one before.
    pub fn generated(&self) -> usize {
        self.fg.as_ref().map_or(0, framegen::FrameGenState::made)
    }

    /// A frame was drawn without being kept for frame generation: the next one kept has none
    /// before it to make images from (they'd be from an older one).
    pub fn forget_generated(&mut self) {
        if let Some(f) = &mut self.fg {
            f.forget();
        }
    }

    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let size = [size[0].max(1), size[1].max(1)];
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("umbara target"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            // Written to as well as drawn into (an image made on the CPU: a thumbnail cut out).
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[COLOR_FORMAT],
        });
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        Target {
            size,
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            color_view: color.create_view(&wgpu::TextureViewDescriptor {
                format: Some(COLOR_FORMAT),
                ..Default::default()
            }),
            display_view: color.create_view(&Default::default()),
            color,
            views: Vec::new(),
            fg: None,
            timer: None,
            stats: DrawStats::default(),
            hdr: None,
        }
    }

    /// The finished image as sRGB-encoded RGBA, to show (the editor registers it with egui).
    pub fn view(&self) -> &wgpu::TextureView {
        &self.display_view
    }

    pub fn texture(&self) -> &wgpu::Texture {
        &self.color
    }

    /// The finished image in linear light (sampled through sRGB), for materials using a
    /// render texture.
    pub fn linear_view(&self) -> &wgpu::TextureView {
        &self.color_view
    }
}

/// A camera's multisampled images (MSAA): what opaque objects and the sky draw into, resolved
/// to the view's one-sample ones for everything after.
struct MsaaTextures {
    depth: wgpu::TextureView,
    normal: wgpu::TextureView,
    velocity: wgpu::TextureView,
    color: wgpu::TextureView,
    weight: wgpu::TextureView,
    env: wgpu::TextureView,
    /// Its depth, for the pass resolving it.
    depth_group: wgpu::BindGroup,
}

impl MsaaTextures {
    fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        samples: u32,
        resolve_layout: &wgpu::BindGroupLayout,
    ) -> MsaaTextures {
        let make = |label, format, sampled: bool| {
            util::view(&device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0].max(1),
                    height: size[1].max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: if sampled {
                    wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
                } else {
                    wgpu::TextureUsages::RENDER_ATTACHMENT
                },
                view_formats: &[],
            }))
        };
        let depth = make("msaa depth", util::DEPTH_FORMAT, true);
        let depth_group = util::bind(device, resolve_layout, &[util::tex(&depth)]);
        MsaaTextures {
            normal: make("msaa normals", util::HDR_FORMAT, false),
            velocity: make("msaa velocity", wgpu::TextureFormat::Rg16Float, false),
            color: make("msaa scene", util::HDR_FORMAT, false),
            weight: make("msaa reflection weight", util::HDR_FORMAT, false),
            env: make("msaa reflection env", util::HDR_FORMAT, false),
            depth,
            depth_group,
        }
    }
}

/// What a camera keeps: its internal-resolution images, its history and its post textures.
struct ViewTextures {
    key: ([u32; 2], [u32; 2], bool, u32),
    /// Its multisampled images, with MSAA.
    msaa: Option<MsaaTextures>,
    internal: [u32; 2],
    depth: wgpu::TextureView,
    normal: wgpu::TextureView,
    velocity: wgpu::TextureView,
    color: wgpu::TextureView,
    /// Reflections' weight and environment, made the first time they're on (the images
    /// below too: a view holds what its effects use, not all of them).
    reflect: Option<[wgpu::TextureView; 2]>,
    /// The opaque scene's colour and depth, copied for shaders that read what's behind
    /// transparent surfaces (`scene_color`, `scene_depth`); the colour's levels each (smaller
    /// ones made for transmission).
    scene_color: wgpu::TextureView,
    scene_levels: Vec<wgpu::TextureView>,
    scene_depth: wgpu::TextureView,
    /// TAA's frames, made the first time it's on.
    history: Option<[wgpu::TextureView; 2]>,
    history_index: usize,
    history_valid: bool,
    post: PostTextures,
    frame_uniform: wgpu::Buffer,
    taa_params: wgpu::Buffer,
    prev_view_proj: Option<Mat4>,
    frames: u64,
    /// The last frame's jitter, internal pixels ([`Renderer::read_upscaler_inputs`]).
    jitter: [f32; 2],
    ao: Option<ao::AoTextures>,
    /// Contact shadows, made the first time they're on.
    contact: Option<contact::ContactTextures>,
    /// The sun's ray-traced shadows' images, made the first time they're on.
    rtshadow: Option<rtshadow::RtShadowTextures>,
    /// Per-pixel realtime global illumination's, made the first time it's on.
    restir: Option<restir::PerPixelGi>,
    /// Volumetric fog, made the first time it's on.
    fog: Option<volumetric::VolumetricTextures>,
    /// The physical sky's clouds, made the first time there are some.
    clouds: Option<atmosphere::CloudTextures>,
    /// God rays, made the first time they're on.
    godrays: Option<godrays::GodRaysTextures>,
    /// Order-independent transparency's images, made the first time it's on.
    oit: Option<oit::OitTextures>,
    /// Subsurface scattering's images, made the first time a surface scatters in view.
    sss: Option<subsurface::SubsurfaceTextures>,
    /// Its particle systems' particles.
    particles: particles::ViewParticles,
    ssr: Option<ssr::SsrTextures>,
    /// Ray-traced reflections' images and frames kept, made the first time they're on.
    rtr: Option<rtr::RtrTextures>,
    ssgi: Option<ssgi::SsgiTextures>,
    ditto: Option<dittosr::DittoTextures>,
    /// The camera's near and far planes and whether it's orthographic (1), as last drawn.
    camera: [f32; 3],
    occlusion: occlusion::OcclusionState,
    /// Occlusion culling on the GPU: what the camera's last frame saw, and its buffers.
    cull: gpu_cull::CullState,
    /// The shadow cascades' big casters drawn in meshlets: each cascade's culling.
    shadow_cull: Vec<gpu_cull::CullState>,
    lens: lens::LensTextures,
    /// Post-processing shaders: two images they take turns drawing into, and a uniform each.
    fx: Option<([wgpu::TextureView; 2], [u32; 2])>,
    fx_params: Vec<wgpu::Buffer>,
}

impl ViewTextures {
    fn new(
        device: &wgpu::Device,
        internal: [u32; 2],
        output: [u32; 2],
        ditto: bool,
        samples: u32,
        resolve_layout: &wgpu::BindGroupLayout,
    ) -> ViewTextures {
        let t = |label, format| util::view(&util::target(device, label, internal, format));
        let depth = util::texture(
            device,
            "depth",
            internal,
            1,
            1,
            util::DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let copy = |label, format| {
            util::view(&util::texture(
                device,
                label,
                internal,
                1,
                1,
                format,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            ))
        };
        let scene_size = if ditto { output } else { internal };
        let (scene_color, scene_levels) = layers::scene_copy(device, internal);
        ViewTextures {
            key: (internal, output, ditto, samples),
            msaa: (samples > 1)
                .then(|| MsaaTextures::new(device, internal, samples, resolve_layout)),
            internal,
            depth: util::view(&depth),
            normal: t("normals", util::HDR_FORMAT),
            velocity: t("velocity", wgpu::TextureFormat::Rg16Float),
            color: t("scene", util::HDR_FORMAT),
            reflect: None,
            scene_color,
            scene_levels,
            scene_depth: copy("depth behind", util::DEPTH_FORMAT),
            history: None,
            history_index: 0,
            history_valid: false,
            post: PostTextures::new(device, output, scene_size),
            frame_uniform: util::uniform(device, "frame", FRAME_SIZE),
            taa_params: util::uniform(device, "taa", 32),
            prev_view_proj: None,
            frames: 0,
            jitter: [0.0, 0.0],
            ao: None,
            contact: None,
            fog: None,
            clouds: None,
            godrays: None,
            oit: None,
            sss: None,
            particles: Default::default(),
            ssr: None,
            rtr: None,
            rtshadow: None,
            restir: None,
            ssgi: None,
            ditto: ditto.then(|| dittosr::DittoTextures::new(device, internal, output)),
            camera: [0.1, 1000.0, 0.0],
            occlusion: occlusion::OcclusionState::default(),
            cull: gpu_cull::CullState::default(),
            shadow_cull: Vec::new(),
            lens: lens::LensTextures::default(),
            fx: None,
            fx_params: Vec::new(),
        }
    }
}

const FRAME_SIZE: u64 = 64 * 8 + 16 * 24;
use objects::OBJECT_FLOATS;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum PassKind {
    Prepass,
    Opaque,
    OpaqueSsr,
    /// The opaque pass with surfaces' light to scatter drawn apart (and reflections').
    OpaqueSss,
    OpaqueSsrSss,
    Transparent,
    /// Transparent surfaces into order-independent transparency's images.
    TransparentOit,
    Pick,
    Shadow,
    ShadowCutout,
    /// The debug views drawn instead of the lit pass: edges, and layers added up.
    Wireframe,
    Overdraw,
}

/// A draw: a mesh with a material, for a run of instances (objects) that share both.
struct Batch {
    mesh: std::sync::Arc<str>,
    material: String,
    first: u32,
    count: u32,
    double_sided: bool,
    /// Its material (for a project shader's pipeline: its variant).
    shader: Option<std::sync::Arc<Material>>,
}

/// By pass, double-sidedness and project shader ([`custom::shader_key`]; `None`: Standard).
type Pipelines =
    std::collections::HashMap<(PassKind, bool, Option<u64>, u32), wgpu::RenderPipeline>;

/// The samples a pixel `kind`'s images have, with `msaa` of them for the view's: opaque
/// objects (and their prepass) multisampled, the rest not.
fn samples_of(kind: PassKind, msaa: u32) -> u32 {
    match kind {
        PassKind::Prepass
        | PassKind::Opaque
        | PassKind::OpaqueSsr
        | PassKind::OpaqueSss
        | PassKind::OpaqueSsrSss
        | PassKind::Wireframe
        | PassKind::Overdraw => msaa,
        _ => 1,
    }
}

pub struct Renderer {
    /// The timer of the target being drawn (between `begin_timing` and `end_timing`): passes
    /// mark their end in it.
    timing: Option<timer::GpuTimer>,
    /// The CPU's time on the pass being encoded (named by the GPU's mark that ends it).
    stage: Option<umbara_assets::profile::Guard>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    caches: Caches,
    view_layout: wgpu::BindGroupLayout,
    object_layout: wgpu::BindGroupLayout,
    forward: wgpu::ShaderModule,
    shadow_module: wgpu::ShaderModule,
    pipelines: Pipelines,
    contact: contact::ContactPipeline,
    /// The samples a pixel of the view being drawn (MSAA; 1 without).
    samples: u32,
    /// Multisampled depth down to one sample a pixel: its pipeline and bind group layout.
    depth_resolve: (wgpu::RenderPipeline, wgpu::BindGroupLayout),
    /// Project shaders' modules and layouts, by [`custom::shader_key`].
    custom: std::collections::HashMap<u64, custom::CustomGpu>,
    /// Post-processing shaders' inputs (the image, its depth) and pipelines by variant.
    post_layout: wgpu::BindGroupLayout,
    post_pipelines: std::collections::HashMap<u64, wgpu::RenderPipeline>,
    /// The objects' records, kept from frame to frame ([`objects`]).
    objects: objects::ObjectTable,
    /// Skinned meshes' bones ([`Skinning`]), as many matrices as fit.
    bones: wgpu::Buffer,
    bone_capacity: u64,
    object_group: wgpu::BindGroup,
    /// The instance list (each instance's object slot), as the vertex shaders read it
    /// ([`cache::instance_layout`]): here each slot itself, as many as `instance_capacity`.
    instances: wgpu::Buffer,
    instance_capacity: u64,
    /// Draws sharing their state sent as one multi-draw ([`indirect`]): where the device can
    /// start an indirect draw at any instance, unless `UMBARA_MULTI_DRAW=0`.
    multi_draw: bool,
    /// The view's draws' arguments.
    indirect: indirect::IndirectPool,
    clusters: Clusters,
    shadows: Shadows,
    /// Views' work made into the GPU's commands piece by piece on worker threads (the
    /// shadows, the prepass) while the rest is recorded: not in the browser, which has none.
    encode_apart: bool,
    environment: environment::Environment,
    /// The physical sky's tables, clouds and their shadow.
    atmosphere: atmosphere::Atmosphere,
    volumetric: volumetric::VolumetricPipelines,
    godrays: godrays::GodRaysPipelines,
    oit: oit::OitComposite,
    subsurface: subsurface::Subsurface,
    /// Where planar reflections are drawn, and the one this view reflects (while it's drawn).
    planar_target: Option<Target>,
    planar_view: Option<wgpu::TextureView>,
    /// The path traced view, made the first time it's shown.
    path: Option<pathtrace::PathTracer>,
    /// The path traced view's hierarchy, its own: built again when what it shows changes, not
    /// when another view (the Game view's realtime light probes) traces something else, which
    /// would start its paths again.
    path_bvh: Option<pathtrace::GpuBvh>,
    /// The scene's hierarchy for rays (realtime light probes, the lightmap bake), built
    /// again when what it was built from changes.
    scene_bvh: Option<pathtrace::GpuBvh>,
    /// A hierarchy being built on another thread (realtime light probes'), and the frame
    /// the last was built at.
    bvh_job: Option<std::sync::Arc<std::sync::Mutex<Option<bvh::SceneBvh>>>>,
    bvh_built: u64,
    /// The first hierarchy built at once, not on another thread (captures: see
    /// [`Renderer::build_rays_at_once`]).
    bvh_at_once: bool,
    /// Realtime light probes, made the first time a view asks for them.
    gi: Option<gi::Gi>,
    /// Realtime global illumination, made the first time a view has it; and what views
    /// without it bind (a grid with no probes).
    ddgi: Option<ddgi::Ddgi>,
    no_ddgi: (wgpu::Buffer, wgpu::Buffer),
    /// The lights realtime global illumination traces: kept, made again only when they
    /// outgrow it.
    ddgi_lights: Option<wgpu::Buffer>,
    particles: particles::ParticlePipelines,
    decals: decal::DecalPipeline,
    post: PostPipelines,
    ao: ao::AoPipelines,
    ssr: ssr::SsrPipelines,
    /// A planar reflection's blur.
    planar: planar::PlanarPipelines,
    planar_blur: Option<planar::PlanarTextures>,
    /// The opaque scene's copy's smaller levels, for rough transmission.
    scene_levels: layers::SceneLevels,
    /// Ray-traced reflections' passes, made the first time they're on.
    rtr: Option<rtr::RtrPipelines>,
    /// The sun's ray-traced shadows' passes, made the first time they're on.
    rtshadow: Option<rtshadow::RtShadowPipelines>,
    /// Per-pixel realtime global illumination's passes, made the first time it's on.
    restir: Option<restir::RestirPipelines>,
    /// Per-pixel GI's cache of the scene's light, every view's (made by the first).
    gi_cache: Option<restir::GiCache>,
    /// The pictures the view's lights shine through.
    cookies: cookies::Cookies,
    ssgi: ssgi::SsgiPipelines,
    ditto: dittosr::DittoPipelines,
    /// Frame generation's passes, made the first time a frame is generated.
    framegen: Option<framegen::FrameGenPipelines>,
    probes: probes::ProbeArray,
    /// Realtime probes' captures, by key: when each was taken (its number) and the filtered
    /// cubemap; and the target they're drawn into.
    captured: std::collections::HashMap<String, (u64, wgpu::Texture)>,
    /// The frame each realtime probe was last in a view: those gone a while are let go.
    captured_seen: std::collections::HashMap<String, u64>,
    capture_target: Option<Target>,
    /// The realtime probes captured this frame (their array layers copied again).
    fresh_probes: std::collections::HashSet<String>,
    /// The view being drawn is its target's first (`slot` 0): it clears the output.
    first_view: bool,
    /// The headroom of the target being drawn (HDR output; 0: SDR).
    headroom: f32,
    linear_clamp: wgpu::Sampler,
    shadow_cmp: wgpu::Sampler,
    white: wgpu::TextureView,
    /// Blue noise for the passes taking random samples ([`noise`]).
    blue_noise: wgpu::TextureView,
    /// A depth texture of one pixel, where a view has no scene behind to read.
    no_depth: wgpu::TextureView,
    frame: u64,
    blits: present::Blits,
    /// Presenting to HDR surfaces ([`hdr`]).
    hdr_present: hdr::HdrPresent,
    occlusion: occlusion::OcclusionPipeline,
    /// Occlusion culling on the GPU in two phases ([`gpu_cull`]), where draws are multi-draws,
    /// unless `UMBARA_GPU_CULLING=0`; otherwise tested on the GPU and read back.
    gpu_culling: bool,
    /// Big meshes drawn in meshlets by the GPU's culling: in the camera's passes, in the
    /// shadow cascades (`UMBARA_MESHLETS`: `0` neither, `main` or `shadows` one), for meshes
    /// of `meshlet_triangles` triangles or more.
    meshlets_main: bool,
    meshlets_shadows: bool,
    meshlet_triangles: u32,
    cull: gpu_cull::CullPipeline,
    lens: lens::LensPipeline,
    /// Objects the last frame left out because something hid them (occlusion culling).
    pub occluded: usize,
    /// What the frame being recorded has asked the GPU to draw so far (from
    /// `begin_timing`).
    stats: DrawStats,
}

/// A post-processing shader's inputs: its uniform, the image, its depth and a sampler.
fn post_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let frag = wgpu::ShaderStages::FRAGMENT;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("post effect"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: frag,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(48),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: frag,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: frag,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: frag,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

fn view_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let all =
        wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE;
    let buffer = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: all,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let tex = |binding, sample_type, view_dimension| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: all,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    };
    let float = wgpu::TextureSampleType::Float { filterable: true };
    let read = wgpu::BufferBindingType::Storage { read_only: true };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("view"),
        entries: &[
            buffer(0, wgpu::BufferBindingType::Uniform),
            buffer(1, read),
            buffer(2, read),
            buffer(3, read),
            tex(
                4,
                wgpu::TextureSampleType::Depth,
                wgpu::TextureViewDimension::D2Array,
            ),
            tex(
                5,
                wgpu::TextureSampleType::Depth,
                wgpu::TextureViewDimension::D2,
            ),
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: all,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
            buffer(7, read),
            buffer(8, wgpu::BufferBindingType::Uniform),
            tex(9, float, wgpu::TextureViewDimension::Cube),
            wgpu::BindGroupLayoutEntry {
                binding: 10,
                visibility: all,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            tex(11, float, wgpu::TextureViewDimension::D2),
            tex(12, float, wgpu::TextureViewDimension::CubeArray),
            buffer(13, read),
            tex(14, float, wgpu::TextureViewDimension::D2),
            tex(15, float, wgpu::TextureViewDimension::D2),
            tex(
                16,
                wgpu::TextureSampleType::Depth,
                wgpu::TextureViewDimension::D2,
            ),
            tex(17, float, wgpu::TextureViewDimension::D2),
            tex(18, float, wgpu::TextureViewDimension::D2),
            buffer(19, wgpu::BufferBindingType::Uniform),
            // Read by pixels only (vertices have as many storage buffers as they may).
            wgpu::BindGroupLayoutEntry {
                binding: 20,
                visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: read,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            tex(21, float, wgpu::TextureViewDimension::D2Array),
        ],
    })
}

fn color_attachment(
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> Option<wgpu::RenderPassColorAttachment<'_>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        },
    })
}

/// A colour attachment: `one` itself, or (with MSAA) `many` resolved into it.
fn attach<'a>(
    one: &'a wgpu::TextureView,
    many: Option<&'a wgpu::TextureView>,
    load: wgpu::LoadOp<wgpu::Color>,
) -> Option<wgpu::RenderPassColorAttachment<'a>> {
    match many {
        Some(m) => resolved_attachment(m, one, load),
        None => color_attachment(one, load),
    }
}

/// A multisampled colour attachment, resolved into `resolve` as the pass ends (and not kept).
fn resolved_attachment<'a>(
    view: &'a wgpu::TextureView,
    resolve: &'a wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> Option<wgpu::RenderPassColorAttachment<'a>> {
    resolved_kept(view, resolve, load, false)
}

/// [`resolved_attachment`], its samples kept (`keep`) for a pass after it to draw on.
fn resolved_kept<'a>(
    view: &'a wgpu::TextureView,
    resolve: &'a wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
    keep: bool,
) -> Option<wgpu::RenderPassColorAttachment<'a>> {
    Some(wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: Some(resolve),
        ops: wgpu::Operations {
            load,
            store: if keep {
                wgpu::StoreOp::Store
            } else {
                wgpu::StoreOp::Discard
            },
        },
    })
}

/// A run of culled draws ([`gpu_cull`]) sharing a pipeline, a material and a mesh page: the
/// first's batch, and its records.
struct CullGroup {
    batch: usize,
    start: u32,
    len: u32,
    /// A record drawn in meshlets: its index (its tally holds how many of its `len` draws
    /// were written).
    parts: Option<u32>,
}

/// The most draws a batch's meshlets may take (instances × meshlets): more, and it's drawn
/// whole.
const MAX_PART_DRAWS: u32 = 1 << 18;

/// The fewest triangles a mesh is drawn in meshlets with: smaller ones gain less on the GPU
/// than their draws (a record and a draw call each instance) cost on the CPU.
const MESHLET_DRAW_TRIANGLES: u32 = 65536;

/// The opaque batches' draws as occlusion culling on the GPU left them (phase `phase`'s
/// arguments and instances): one multi-draw a group.
#[allow(clippy::too_many_arguments)]
fn draw_culled(
    pass: &mut wgpu::RenderPass<'_>,
    list: &[Batch],
    groups: &[CullGroup],
    kind: PassKind,
    msaa: u32,
    pipelines: &Pipelines,
    caches: &Caches,
    cull: &gpu_cull::CullState,
    phase: usize,
    stats: &mut PassStats,
) {
    let (Some(args), Some(instances)) = (&cull.args[phase], &cull.instances) else {
        return;
    };
    pass.set_vertex_buffer(1, instances.slice(..));
    stats.buffers += 1;
    let samples = samples_of(kind, msaa);
    let mut page = None;
    let mut pipeline: Option<&wgpu::RenderPipeline> = None;
    for g in groups {
        let b = &list[g.batch];
        let (Some(mesh), Some(mat), Some(p)) = (
            caches.meshes.get(&*b.mesh),
            caches.materials.get(&b.material),
            pipelines.get(&(
                kind,
                b.double_sided,
                pipeline_key(b.shader.as_deref()),
                samples,
            )),
        ) else {
            continue;
        };
        if !pipeline.is_some_and(|q| std::ptr::eq(q, p)) {
            pass.set_pipeline(p);
            pipeline = Some(p);
            stats.pipelines += 1;
        }
        // A group is a material's (or its page's): each sets its own.
        pass.set_bind_group(2, &mat.group, &[]);
        stats.bind_groups += 1;
        if page != Some(mesh.slot.page) {
            caches.arena.bind(pass, mesh.slot);
            page = Some(mesh.slot.page);
            stats.buffers += 2;
        }
        match (g.parts, &cull.tally[phase]) {
            // As many as were written, where the device can take the count from a buffer.
            (Some(r), Some(tally)) if cull.draw_count => pass.multi_draw_indexed_indirect_count(
                args,
                u64::from(g.start) * 20,
                tally,
                u64::from(r) * 16 + 4,
                g.len,
            ),
            _ => pass.multi_draw_indexed_indirect(args, u64::from(g.start) * 20, g.len),
        }
        stats.calls += 1;
        stats.draws += g.len;
    }
}

/// The pass bringing a multisampled depth image down to one sample a pixel (the nearest), and
/// its bind group layout (the multisampled depth).
fn depth_resolve_pipeline(device: &wgpu::Device) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let module = util::module(
        device,
        "depth resolve",
        &[include_str!("shaders/depth_resolve.wgsl")],
    );
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("depth resolve"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: true,
            },
            count: None,
        }],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("depth resolve"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("depth resolve"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_resolve"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: util::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_resolve"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    });
    (pipeline, layout)
}

fn depth_attachment(
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<f32>,
) -> Option<wgpu::RenderPassDepthStencilAttachment<'_>> {
    Some(wgpu::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(wgpu::Operations {
            load,
            store: wgpu::StoreOp::Store,
        }),
        stencil_ops: None,
    })
}

/// Room for an instance list of `n` (each instance's object slot).
fn instance_buffer(device: &wgpu::Device, n: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"),
        size: n * cache::INSTANCE_STRIDE,
        // (Read by occlusion culling on the GPU too.)
        usage: wgpu::BufferUsages::VERTEX
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    })
}

/// `list`'s draws, with `kind`'s pipelines. With `multi` (a device that can start an
/// indirect draw at any instance), those that share a pipeline, a material and a mesh page go
/// as one multi-draw, their arguments in its pool.
#[allow(clippy::too_many_arguments)]
fn draw_batches(
    pass: &mut wgpu::RenderPass<'_>,
    list: &[Batch],
    kind: PassKind,
    msaa: u32,
    pipelines: &Pipelines,
    caches: &Caches,
    stats: &mut PassStats,
    multi: Option<(&wgpu::Device, &mut indirect::IndirectPool)>,
) {
    let samples = samples_of(kind, msaa);
    let mut page = None;
    let mut pipeline: Option<&wgpu::RenderPipeline> = None;
    let mut group: Option<&wgpu::BindGroup> = None;
    let mut gather = indirect::Gather::new(multi);
    for b in list {
        let (Some(mesh), Some(mat), Some(p)) = (
            caches.meshes.get(&*b.mesh),
            caches.materials.get(&b.material),
            pipelines.get(&(
                kind,
                b.double_sided,
                pipeline_key(b.shader.as_deref()),
                samples,
            )),
        ) else {
            continue;
        };
        if mesh.count == 0 {
            continue;
        }
        // Only what changes from the draw before is set again (the draws gathered with
        // what was set sent first).
        let new_pipeline = !pipeline.is_some_and(|q| std::ptr::eq(q, p));
        let new_group = !group.is_some_and(|g| std::ptr::eq(g, &mat.group));
        let new_page = page != Some(mesh.slot.page);
        if new_pipeline || new_group || new_page {
            gather.flush(pass, stats);
        }
        if new_pipeline {
            pass.set_pipeline(p);
            pipeline = Some(p);
            stats.pipelines += 1;
        }
        if new_group {
            pass.set_bind_group(2, &mat.group, &[]);
            group = Some(&mat.group);
            stats.bind_groups += 1;
        }
        if new_page {
            caches.arena.bind(pass, mesh.slot);
            page = Some(mesh.slot.page);
            stats.buffers += 2;
        }
        gather.draw(
            pass,
            indirect::args(
                mesh.slot.indices(),
                mesh.slot.base_vertex(),
                b.first..b.first + b.count,
            ),
            stats,
        );
    }
    gather.flush(pass, stats);
}

/// The Wireframe and Overdraw debug views: every batch (opaque and transparent) drawn with
/// `kind`'s pipeline, a mesh's edges for the wireframe.
#[allow(clippy::too_many_arguments)]
fn draw_debug(
    pass: &mut wgpu::RenderPass<'_>,
    list: &[&Batch],
    kind: PassKind,
    msaa: u32,
    pipelines: &Pipelines,
    caches: &Caches,
    group: &wgpu::BindGroup,
    stats: &mut PassStats,
) {
    let samples = samples_of(kind, msaa);
    pass.set_bind_group(2, group, &[]);
    stats.bind_groups += 1;
    for b in list {
        let (Some(mesh), Some(p)) = (
            caches.meshes.get(&*b.mesh),
            pipelines.get(&(kind, b.double_sided, None, samples)),
        ) else {
            continue;
        };
        let edges = match (kind, &mesh.edges) {
            (PassKind::Wireframe, Some((edges, n))) => Some((edges, *n)),
            (PassKind::Wireframe, None) => continue,
            _ => None,
        };
        if edges.map_or(mesh.count, |e| e.1) == 0 {
            continue;
        }
        pass.set_pipeline(p);
        caches.arena.bind(pass, mesh.slot);
        let instances = b.first..b.first + b.count;
        match edges {
            // The edges index the mesh's vertices as its triangles do.
            Some((edges, n)) => {
                pass.set_index_buffer(edges.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..n, mesh.slot.base_vertex(), instances);
            }
            None => pass.draw_indexed(mesh.slot.indices(), mesh.slot.base_vertex(), instances),
        }
        stats.pipelines += 1;
        stats.buffers += 2;
        // (The wireframe's lines counted as their mesh's triangles.)
        stats.draw(mesh.count, b.count);
    }
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let caches = Caches::new(device, queue);
        let view_layout = view_layout(device);
        let object_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("objects"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let forward = util::module(
            device,
            "forward",
            &[
                util::STRUCTS,
                util::VIEW,
                util::OBJECT,
                util::STANDARD,
                custom::DEFAULT_LIGHT,
                custom::DEFAULT_AMBIENT,
                crate::ddgi::SAMPLE,
                include_str!("shaders/forward.wgsl"),
            ],
        );
        let shadow_module = util::module(
            device,
            "shadow casters",
            &[
                util::STRUCTS,
                util::OBJECT,
                util::STANDARD,
                include_str!("shaders/shadow.wgsl"),
            ],
        );
        let blue_noise = noise::texture(device, queue);
        let linear_clamp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let shadow_cmp = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow compare"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let objects = objects::ObjectTable::new(device);
        let bones = util::storage_buffer(device, "bones", 64 * 64);
        let object_group = util::bind(
            device,
            &object_layout,
            &[
                objects.buffer.as_entire_binding(),
                bones.as_entire_binding(),
            ],
        );
        let white_tex = util::texture(
            device,
            "white",
            [1, 1],
            1,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            white_tex.as_image_copy(),
            &[255u8; 4],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let white = util::view(&white_tex);
        let no_depth = util::view(&util::texture(
            device,
            "no depth",
            [1, 1],
            1,
            1,
            util::DEPTH_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING,
        ));
        let environment = environment::Environment::new(device, &view_layout, &linear_clamp);
        let volumetric = volumetric::VolumetricPipelines::new(device, &view_layout);
        let godrays = godrays::GodRaysPipelines::new(device);
        let oit = oit::OitComposite::new(device);
        let subsurface = subsurface::Subsurface::new(device);
        let particles = particles::ParticlePipelines::new(device, queue);
        let decals = decal::DecalPipeline::new(device, &view_layout);
        Renderer {
            timing: None,
            stage: None,
            device: device.clone(),
            queue: queue.clone(),
            caches,
            forward,
            shadow_module,
            pipelines: Pipelines::new(),
            contact: contact::ContactPipeline::new(device),
            samples: 1,
            depth_resolve: depth_resolve_pipeline(device),
            custom: std::collections::HashMap::new(),
            post_layout: post_layout(device),
            post_pipelines: std::collections::HashMap::new(),
            objects,
            bones,
            bone_capacity: 64,
            object_group,
            instances: instance_buffer(device, 256),
            instance_capacity: 256,
            multi_draw: indirect::available(device),
            indirect: indirect::IndirectPool::default(),
            clusters: Clusters::new(device),
            shadows: Shadows::new(device, 2048),
            encode_apart: !cfg!(target_arch = "wasm32"),
            occlusion: occlusion::OcclusionPipeline::new(device),
            gpu_culling: indirect::available(device)
                && std::env::var("UMBARA_GPU_CULLING").map_or(true, |v| v != "0"),
            meshlets_main: std::env::var("UMBARA_MESHLETS").map_or(true, |v| v == "main"),
            meshlets_shadows: std::env::var("UMBARA_MESHLETS").map_or(true, |v| v == "shadows"),
            meshlet_triangles: std::env::var("UMBARA_MESHLET_TRIANGLES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(MESHLET_DRAW_TRIANGLES),
            cull: gpu_cull::CullPipeline::new(device),
            lens: lens::LensPipeline::new(device),
            occluded: 0,
            stats: DrawStats::default(),
            environment,
            volumetric,
            godrays,
            oit,
            subsurface,
            planar_target: None,
            planar_view: None,
            path: None,
            path_bvh: None,
            scene_bvh: None,
            bvh_job: None,
            bvh_built: 0,
            bvh_at_once: false,
            gi: None,
            ddgi: None,
            no_ddgi: (
                util::uniform(device, "no ddgi", 32),
                util::storage_buffer(device, "no ddgi", 16),
            ),
            ddgi_lights: None,
            particles,
            decals,
            post: PostPipelines::new(device, queue),
            ao: ao::AoPipelines::new(device, queue),
            ssr: ssr::SsrPipelines::new(device),
            planar: planar::PlanarPipelines::new(device),
            planar_blur: None,
            scene_levels: layers::SceneLevels::new(device),
            rtr: None,
            rtshadow: None,
            restir: None,
            gi_cache: None,
            cookies: cookies::Cookies::new(device, queue),
            atmosphere: atmosphere::Atmosphere::new(device, queue),
            ssgi: ssgi::SsgiPipelines::new(device, queue, &view_layout),
            ditto: dittosr::DittoPipelines::new(device, queue),
            framegen: None,
            probes: probes::ProbeArray::new(device),
            captured: std::collections::HashMap::new(),
            captured_seen: std::collections::HashMap::new(),
            first_view: true,
            headroom: 0.0,
            capture_target: None,
            fresh_probes: std::collections::HashSet::new(),
            linear_clamp,
            shadow_cmp,
            white,
            blue_noise,
            no_depth,
            view_layout,
            object_layout,
            frame: 0,
            blits: Default::default(),
            hdr_present: Default::default(),
        }
    }

    /// Writes the objects' records that changed ([`objects`]), the skinned ones' bones (16
    /// floats each) and the view's instance list (`instances`: each instance's object slot),
    /// growing their buffers when they don't fit.
    fn upload_objects(&mut self, bones: &[f32], instances: &[u32]) {
        let device = &self.device;
        let nb = (bones.len() / 16) as u64;
        let n = instances.len() as u64;
        let mut grown = self.objects.upload(device, &self.queue);
        if nb > self.bone_capacity {
            self.bone_capacity = nb.next_power_of_two();
            self.bones = util::storage_buffer(device, "bones", self.bone_capacity * 64);
            grown = true;
        }
        if n > self.instance_capacity {
            self.instance_capacity = n.next_power_of_two();
            self.instances = instance_buffer(device, self.instance_capacity);
        }
        if grown {
            self.object_group = util::bind(
                device,
                &self.object_layout,
                &[
                    self.objects.buffer.as_entire_binding(),
                    self.bones.as_entire_binding(),
                ],
            );
        }
        if !instances.is_empty() {
            self.queue
                .write_buffer(&self.instances, 0, bytemuck::cast_slice(instances));
        }
        if !bones.is_empty() {
            self.queue.write_buffer(&self.bones, 0, util::f32s(bones));
        }
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Makes sure `target` is `size`; returns whether it was (re)created.
    /// Bakes a reflection probe at `center`: the scene as `template` shows it (its sky, lights
    /// and quality), the items on the layers of `culling_mask`, drawn in the six directions
    /// around the point, filtered into one mip per roughness. `None` if the GPU couldn't read
    /// it back.
    pub fn bake_probe(
        &mut self,
        template: &View,
        items: &[DrawItem],
        center: Vec3,
        culling_mask: u32,
    ) -> Option<probes::ProbeImage> {
        let device = self.device.clone();
        let queue = self.queue.clone();
        let filtered = self.capture_probe(template, items, center, culling_mask)?;
        read_probe(&device, &queue, &filtered)
    }

    /// A reflection probe made from a panorama (`image`: high dynamic range, 2:1, mapped as
    /// a sky's HDRI is) instead of the scene: its six faces drawn from it, filtered as a bake
    /// is. `None` when it isn't a high dynamic range image or can't be read back.
    pub fn bake_probe_from_panorama(&mut self, image: &ImageData) -> Option<probes::ProbeImage> {
        let (w, h) = (image.width as usize, image.height as usize);
        if w == 0 || h == 0 || image.hdr.len() != w * h * 4 {
            return None;
        }
        let device = self.device.clone();
        let queue = self.queue.clone();
        let size = environment::ENV_SIZE;
        let cube = util::texture(
            &device,
            "probe from panorama",
            [size; 2],
            6,
            environment::ENV_MIPS,
            util::HDR_FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let face = util::texture(
            &device,
            "probe face from panorama",
            [size; 2],
            1,
            1,
            util::HDR_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let face_view = face.create_view(&Default::default());
        for (f, texels) in panorama_faces(image, size).iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &face,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 8),
                    rows_per_image: Some(size),
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
            );
            let mut encoder = device.create_command_encoder(&Default::default());
            self.environment
                .probe_face(&device, &queue, &mut encoder, &cube, f as u32, &face_view);
            queue.submit([encoder.finish()]);
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        let filtered = self
            .environment
            .filter_probe(&device, &queue, &mut encoder, &cube);
        queue.submit([encoder.finish()]);
        read_probe(&device, &queue, &filtered)
    }

    /// Bakes a light probe at `center`: what a reflection probe there sees, as the light a
    /// matte surface facing each way gets (see [`light_probes`]).
    pub fn bake_light_probe(
        &mut self,
        template: &View,
        items: &[DrawItem],
        center: Vec3,
    ) -> Option<[f32; light_probes::SH]> {
        self.bake_probe(template, items, center, u32::MAX)
            .map(|image| light_probes::project(&image))
    }

    /// What a probe at `center` sees, on the GPU: the scene as `template` shows it (the items
    /// on the layers of `culling_mask`), drawn in the six directions around the point and
    /// filtered into one mip per roughness.
    fn capture_probe(
        &mut self,
        template: &View,
        items: &[DrawItem],
        center: Vec3,
        culling_mask: u32,
    ) -> Option<wgpu::Texture> {
        let picked: Vec<DrawItem>;
        let items = if culling_mask == u32::MAX {
            items
        } else {
            picked = items
                .iter()
                .filter(|i| culling_mask & (1u32 << (i.layer & 31)) != 0)
                .cloned()
                .collect();
            &picked
        };
        let device = self.device.clone();
        let queue = self.queue.clone();
        let size = environment::ENV_SIZE;
        let cube = util::texture(
            &device,
            "probe capture",
            [size; 2],
            6,
            environment::ENV_MIPS,
            util::HDR_FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        // Cube faces +X, -X, +Y, -Y, +Z, -Z: where each looks, and its up.
        let faces = [
            (Vec3::X, Vec3::Y),
            (Vec3::NEG_X, Vec3::Y),
            (Vec3::Y, Vec3::NEG_Z),
            (Vec3::NEG_Y, Vec3::Z),
            (Vec3::Z, Vec3::Y),
            (Vec3::NEG_Z, Vec3::Y),
        ];
        let mut target = self
            .capture_target
            .take()
            .unwrap_or_else(|| Target::new(&device, [size; 2]));
        let near = 0.05;
        let far = template.far.max(near * 10.0);
        for (f, (dir, up)) in faces.into_iter().enumerate() {
            let mut v = template.clone();
            v.view = glam::camera::rh::view::look_to_mat4(center, dir, up);
            v.proj = glam::camera::rh::proj::directx::perspective(
                std::f32::consts::FRAC_PI_2,
                1.0,
                near,
                far,
            );
            v.eye = center;
            v.forward = dir;
            v.orthographic = false;
            v.near = near;
            v.far = far;
            v.probes.clear();
            v.grid = None;
            // The scene as it's lit: not a debug view the template shows (a path traced
            // one's paths would start again with each face).
            v.debug = DebugView::Lit;
            v.quality.render_scale = 1.0;
            v.quality.upscaler = Upscaler::Bilinear;
            v.quality.anti_aliasing = AntiAliasing::None;
            v.quality.ssr = false;
            v.quality.bloom = false;
            // Each probe's faces share the capture's slots: what one probe's face found
            // hidden says nothing of another's.
            v.quality.occlusion_culling = false;
            v.post.auto_exposure = false;
            // Only the main view's: a mirror (drawn from the face, it'd take the shared
            // mirror image), particles (stepped six times more), light probes traced again.
            v.planar = None;
            v.hdr_only = true;
            v.particles.clear();
            v.gi.clear();
            if let Some(g) = &mut v.realtime_gi {
                g.update = false;
            }
            self.render_camera(
                &mut target,
                f,
                &v,
                items,
                [0.0, 0.0, size as f32, size as f32],
            );
            let Some(color) = target
                .views
                .get(f)
                .and_then(|v| v.as_ref())
                .map(|v| v.color.clone())
            else {
                self.capture_target = Some(target);
                return None;
            };
            let mut encoder = device.create_command_encoder(&Default::default());
            self.environment
                .probe_face(&device, &queue, &mut encoder, &cube, f as u32, &color);
            queue.submit([encoder.finish()]);
        }
        self.capture_target = Some(target);
        let mut encoder = device.create_command_encoder(&Default::default());
        let filtered = self
            .environment
            .filter_probe(&device, &queue, &mut encoder, &cube);
        queue.submit([encoder.finish()]);
        Some(filtered)
    }

    /// Lets materials sample `target` (a camera's render texture) through textures whose
    /// key is `key`.
    pub fn bind_render_texture(&mut self, key: &str, target: &Target) {
        self.caches
            .external_texture(key, target.linear_view(), target.id);
    }

    pub fn fit(&self, target: &mut Option<Target>, size: [u32; 2]) -> bool {
        let size = [size[0].max(1), size[1].max(1)];
        if target.as_ref().is_some_and(|t| t.size == size) {
            return false;
        }
        *target = Some(Target::new(&self.device, size));
        true
    }

    /// The samples a pixel MSAA can use for `wanted`: 1 (off), 4 (which every GPU has), or 2
    /// and 8 where the device can tell they work (otherwise 4).
    fn supported_samples(&self, wanted: u32) -> u32 {
        let specific = self
            .device
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
        match wanted {
            0 | 1 => 1,
            2 | 8 if specific => wanted,
            _ => 4,
        }
    }

    /// The pipeline for `kind` (with a project shader: `material`'s, of its variant).
    fn ensure_pipeline(&mut self, kind: PassKind, double_sided: bool, material: Option<&Material>) {
        let samples = samples_of(kind, self.samples);
        let key = (kind, double_sided, pipeline_key(material), samples);
        if self.pipelines.contains_key(&key) {
            return;
        }
        let custom = match material.and_then(|m| m.custom.as_ref()) {
            Some(c) => match self.custom.get(&c.key) {
                // A surface shader (a post-processing one doesn't draw meshes).
                Some(g) if g.forward.is_some() => Some((g, c.constants.as_slice())),
                // Its shader didn't pass the check: it isn't drawn.
                _ => return,
            },
            None => None,
        };
        let p = self.make_pipeline(kind, double_sided, custom, samples);
        self.pipelines.insert(key, p);
    }

    /// Whether `view`'s opaque passes write reflections' images, and whether they may
    /// scatter light under the surface (if something that scatters is drawn): what picks
    /// their pipelines, the same for a frame and for [`Renderer::prewarm`].
    fn lit_passes(&self, view: &View) -> (bool, bool) {
        let q = &view.quality;
        let debug = matches!(view.debug, DebugView::Wireframe | DebugView::Overdraw);
        let ssr_on = q.ssr && view.post.ssr_intensity > 0.0 && !debug;
        // Screen-space subsurface: one sample a pixel (and the GPU takes reflections' images
        // and its own at once).
        let sss = q.subsurface
            && !debug
            && self.samples == 1
            && (!ssr_on || self.device.limits().max_color_attachment_bytes_per_sample >= 36);
        (ssr_on, sss)
    }

    /// Readies everything `items` need to be drawn from `view`, so their first frame doesn't
    /// stop to make it: meshes and materials uploaded, and the pipelines of every pass they
    /// go through compiled (on every core). For a scene just loaded.
    pub fn prewarm(&mut self, view: &View, items: &[DrawItem]) {
        self.prepare_items(items);
        let q = &view.quality;
        let msaa = self.supported_samples(q.msaa);
        // As the frame picks them: with reflections only if the camera shows some, and, with
        // something that scatters among them (which, once in view, switches every opaque
        // material over), the subsurface ones as well.
        let (ssr_on, sss_can) = self.lit_passes(view);
        let scatters = sss_can
            && items
                .iter()
                .any(|i| !i.material.blended() && i.material.scatters());
        let mains: &[PassKind] = match (ssr_on, scatters) {
            (true, true) => &[PassKind::OpaqueSsr, PassKind::OpaqueSsrSss],
            (true, false) => &[PassKind::OpaqueSsr],
            (false, true) => &[PassKind::Opaque, PassKind::OpaqueSss],
            (false, false) => &[PassKind::Opaque],
        };
        let mut wanted: Vec<(PassKind, bool, Option<std::sync::Arc<Material>>)> = Vec::new();
        // The shadow passes' own, which every frame with shadows makes.
        if q.shadow_resolution > 0 {
            for kind in [PassKind::Shadow, PassKind::ShadowCutout] {
                for ds in [false, true] {
                    if !self.pipelines.contains_key(&(kind, ds, None, 1)) {
                        wanted.push((kind, ds, None));
                    }
                }
            }
        }
        for it in items {
            let m = &it.material;
            let shader = m.custom.is_some().then(|| m.clone());
            let mut kinds =
                if m.blended() && q.oit && m.surface != Surface::Additive && !m.transmits() {
                    vec![PassKind::TransparentOit]
                } else if m.blended() {
                    vec![PassKind::Transparent]
                } else {
                    let mut k = vec![PassKind::Prepass];
                    k.extend_from_slice(mains);
                    k
                };
            if it.cast_shadows && q.shadow_resolution > 0 {
                kinds.push(if m.surface == Surface::Cutout {
                    PassKind::ShadowCutout
                } else {
                    PassKind::Shadow
                });
            }
            for kind in kinds {
                let key = (
                    kind,
                    m.double_sided,
                    pipeline_key(Some(m)),
                    samples_of(kind, msaa),
                );
                if self.pipelines.contains_key(&key)
                    || wanted.iter().any(|(k, d, s)| {
                        (*k, *d, pipeline_key(s.as_deref()), samples_of(*k, msaa)) == key
                    })
                {
                    continue;
                }
                wanted.push((kind, m.double_sided, shader.clone()));
            }
        }
        // Project shaders that didn't pass their check aren't drawn: nothing to make.
        wanted.retain(|(_, _, s)| {
            s.as_ref()
                .and_then(|m| m.custom.as_ref())
                .is_none_or(|c| self.custom.get(&c.key).is_some_and(|g| g.forward.is_some()))
        });
        let made: Vec<std::sync::Mutex<Option<wgpu::RenderPipeline>>> =
            wanted.iter().map(|_| std::sync::Mutex::new(None)).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let this = &*self;
        let work = || {
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((kind, ds, m)) = wanted.get(i) else {
                    break;
                };
                let custom = m
                    .as_ref()
                    .and_then(|m| m.custom.as_ref())
                    .and_then(|c| this.custom.get(&c.key).map(|g| (g, c.constants.as_slice())));
                let p = this.make_pipeline(*kind, *ds, custom, samples_of(*kind, msaa));
                if let Ok(mut slot) = made[i].lock() {
                    *slot = Some(p);
                }
            }
        };
        // The browser has no threads (and makes pipelines in its own process anyway).
        if cfg!(target_arch = "wasm32") {
            work();
        } else {
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
            std::thread::scope(|s| {
                for _ in 0..threads.min(wanted.len()) {
                    s.spawn(work);
                }
            });
        }
        for ((kind, ds, m), p) in wanted.into_iter().zip(made) {
            if let Some(p) = p.into_inner().ok().flatten() {
                self.pipelines.insert(
                    (kind, ds, pipeline_key(m.as_deref()), samples_of(kind, msaa)),
                    p,
                );
            }
        }
    }

    /// The scene's hierarchy for rays, built (again) from `items` when they changed.
    fn ensure_bvh(&mut self, items: &[DrawItem]) {
        fresh_bvh(&self.device, &self.queue, &mut self.scene_bvh, items);
    }

    /// The scene's hierarchy for realtime light probes: built on another thread (in the
    /// browser, at once) when what it was built from changed, at most every 120 frames, so
    /// a big scene's build (a third of a second for a million triangles) doesn't stop frames.
    /// With ray queries there's nothing to build on the CPU: the scene's objects are where
    /// they are now, every frame something changed ([`hwrt`]).
    fn ensure_bvh_soon(&mut self, items: &[DrawItem]) {
        if hwrt::enabled(&self.device) {
            self.ensure_bvh(items);
            return;
        }
        let done = self.bvh_job.as_ref().and_then(|job| {
            job.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        });
        if let Some(built) = done {
            self.scene_bvh = Some(pathtrace::upload_bvh(&self.device, &self.queue, &built));
            self.bvh_job = None;
            self.bvh_built = self.frame;
        }
        if self.bvh_at_once && self.scene_bvh.is_none() {
            self.bvh_job = None;
            self.ensure_bvh(items);
            self.bvh_built = self.frame;
            return;
        }
        if self.bvh_job.is_some() {
            return;
        }
        let signature = bvh::signature(items);
        let have = self.scene_bvh.as_ref().map(|b| b.signature);
        if have == Some(signature) || (have.is_some() && self.frame - self.bvh_built < 120) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let items = items.to_vec();
            let job = std::sync::Arc::new(std::sync::Mutex::new(None));
            let out = job.clone();
            std::thread::spawn(move || {
                let built = bvh::build(&items);
                *out.lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(built);
            });
            self.bvh_job = Some(job);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let built = bvh::build(items);
            self.scene_bvh = Some(pathtrace::upload_bvh(&self.device, &self.queue, &built));
            self.bvh_built = self.frame;
        }
    }

    /// The texture quality, for every view it draws (their textures are shared): textures
    /// with mipmaps leave out their `reduction` largest levels (0 their full size, 1 half, 2
    /// a quarter, 3 an eighth as wide and high). A change uploads them again as they're drawn.
    pub fn set_texture_quality(&mut self, reduction: u32) {
        self.caches.set_texture_reduction(reduction);
    }

    /// The texture quality it draws at (see [`Renderer::set_texture_quality`]): for views
    /// drawn beside others (an editor's previews), to draw at the same and not have every
    /// texture uploaded again at each.
    pub fn texture_quality(&self) -> u32 {
        self.caches.texture_reduction()
    }

    /// Builds the scene's first hierarchy for rays (realtime global illumination and light
    /// probes) at once, not on another thread: for captures, whose few frames would all go by
    /// before one's built, tracing nothing. Later ones are built on another thread still.
    pub fn build_rays_at_once(&mut self, on: bool) {
        self.bvh_at_once = on;
    }

    /// How many pipelines it has made.
    pub fn pipeline_count(&self) -> usize {
        self.pipelines.len()
    }

    /// Readies the GPU for `items`' meshes and materials (project shaders' modules too).
    /// Keeps what `items` need on the GPU without drawing them (what a camera leaves out of
    /// view): uploaded if they aren't, and kept from being dropped as unused.
    pub fn keep_ready(&mut self, items: &[DrawItem]) {
        if !items.is_empty() {
            let _s = umbara_assets::profile::scope("Render: Keep Ready");
            self.prepare_items(items);
        }
    }

    fn prepare_items(&mut self, items: &[DrawItem]) {
        let device = self.device.clone();
        let queue = self.queue.clone();
        // Most items share their mesh and material with others: each is readied once (by
        // what it is: the items keep them alive, so no other takes their address meanwhile).
        let mut meshes = util::PtrSet::default();
        let mut materials = util::PtrSet::default();
        for item in items {
            let mesh = (
                Arc::as_ptr(&item.mesh) as usize,
                Arc::as_ptr(&item.mesh_key) as *const u8 as usize,
                item.mesh.revision,
            );
            if meshes.insert(mesh) {
                self.caches
                    .mesh(&device, &queue, &item.mesh_key, &item.mesh);
            }
            if !materials.insert((Arc::as_ptr(&item.material) as usize, 0, 0)) {
                continue;
            }
            if let Some(c) = &item.material.custom
                && !self.custom.contains_key(&c.key)
                && custom::check_cached(&c.shader).is_ok()
            {
                self.custom
                    .insert(c.key, custom::CustomGpu::new(&device, &c.shader));
            }
            let layout = item
                .material
                .custom
                .as_ref()
                .and_then(|c| self.custom.get(&c.key))
                .map(|g| &g.layout);
            self.caches
                .material(&device, &queue, &item.material, layout);
        }
    }

    fn make_pipeline(
        &self,
        kind: PassKind,
        double_sided: bool,
        custom: Option<(&custom::CustomGpu, &[(String, f64)])>,
        samples: u32,
    ) -> wgpu::RenderPipeline {
        let constants: Vec<(&str, f64)> = custom
            .map(|(_, c)| c.iter().map(|(n, v)| (n.as_str(), *v)).collect())
            .unwrap_or_default();
        let custom = custom.map(|(g, _)| g);
        let options = wgpu::PipelineCompilationOptions {
            constants: &constants,
            ..Default::default()
        };
        let device = &self.device;
        let shadow = matches!(kind, PassKind::Shadow | PassKind::ShadowCutout);
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("forward"),
            bind_group_layouts: &[
                Some(if shadow {
                    &self.shadows.pass_layout
                } else {
                    &self.view_layout
                }),
                Some(&self.object_layout),
                Some(match custom {
                    Some(c) => &c.layout,
                    None => &self.caches.material_layout,
                }),
            ],
            immediate_size: 0,
        });
        let target = |format, blend| {
            Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let premultiplied = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let less_equal = wgpu::CompareFunction::LessEqual;
        let (targets, entry, depth_write, compare): (
            Vec<Option<wgpu::ColorTargetState>>,
            Option<&str>,
            bool,
            wgpu::CompareFunction,
        ) = match kind {
            PassKind::Prepass => (
                vec![
                    target(util::HDR_FORMAT, None),
                    target(wgpu::TextureFormat::Rg16Float, None),
                ],
                Some("fs_prepass"),
                true,
                wgpu::CompareFunction::Less,
            ),
            PassKind::Opaque => (
                vec![target(util::HDR_FORMAT, None)],
                Some("fs_opaque"),
                false,
                less_equal,
            ),
            PassKind::OpaqueSsr => (
                vec![
                    target(util::HDR_FORMAT, None),
                    target(util::HDR_FORMAT, None),
                    target(util::HDR_FORMAT, None),
                ],
                Some("fs_opaque_ssr"),
                false,
                less_equal,
            ),
            PassKind::OpaqueSss => (
                vec![
                    target(util::HDR_FORMAT, None),
                    target(subsurface::LIGHT_FORMAT, None),
                    target(subsurface::PROFILE_FORMAT, None),
                ],
                Some("fs_opaque_sss"),
                false,
                less_equal,
            ),
            PassKind::OpaqueSsrSss => (
                vec![
                    target(util::HDR_FORMAT, None),
                    target(util::HDR_FORMAT, None),
                    target(util::HDR_FORMAT, None),
                    target(subsurface::LIGHT_FORMAT, None),
                    target(subsurface::PROFILE_FORMAT, None),
                ],
                Some("fs_opaque_ssr_sss"),
                false,
                less_equal,
            ),
            PassKind::Transparent => (
                vec![target(util::HDR_FORMAT, Some(premultiplied))],
                Some("fs_transparent"),
                false,
                less_equal,
            ),
            PassKind::TransparentOit => (
                oit::targets(),
                Some("fs_transparent_oit"),
                false,
                less_equal,
            ),
            PassKind::Pick => (
                vec![target(wgpu::TextureFormat::R32Uint, None)],
                Some("fs_pick"),
                true,
                wgpu::CompareFunction::Less,
            ),
            PassKind::Wireframe => (
                vec![target(util::HDR_FORMAT, None)],
                Some("fs_wireframe"),
                false,
                wgpu::CompareFunction::Always,
            ),
            PassKind::Overdraw => (
                vec![target(
                    util::HDR_FORMAT,
                    Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                )],
                Some("fs_overdraw"),
                false,
                wgpu::CompareFunction::Always,
            ),
            PassKind::Shadow => (vec![], None, true, less_equal),
            PassKind::ShadowCutout => (vec![], Some("fs_shadow_cutout"), true, less_equal),
        };
        let module = match (custom, shadow) {
            (Some(c), true) => c.shadow.as_ref().unwrap_or(&self.shadow_module),
            (Some(c), false) => c.forward.as_ref().unwrap_or(&self.forward),
            (None, true) => &self.shadow_module,
            (None, false) => &self.forward,
        };
        let vertex_layout = cache::vertex_layout();
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("forward"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some(if shadow { "vs_shadow" } else { "vs_main" }),
                compilation_options: options.clone(),
                buffers: &[Some(vertex_layout), Some(cache::instance_layout())],
            },
            primitive: wgpu::PrimitiveState {
                topology: if kind == PassKind::Wireframe {
                    wgpu::PrimitiveTopology::LineList
                } else {
                    wgpu::PrimitiveTopology::TriangleList
                },
                cull_mode: if double_sided || kind == PassKind::Wireframe {
                    None
                } else {
                    Some(wgpu::Face::Back)
                },
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: util::DEPTH_FORMAT,
                depth_write_enabled: Some(depth_write),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias: if shadow {
                    wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    }
                } else {
                    Default::default()
                },
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            fragment: entry.map(|e| wgpu::FragmentState {
                module,
                entry_point: Some(e),
                compilation_options: options.clone(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Draws `items` as seen from `view` into the whole of `target`.
    pub fn render(&mut self, target: &mut Target, view: &View, items: &[DrawItem]) {
        let size = target.size;
        self.render_camera(
            target,
            0,
            view,
            items,
            [0.0, 0.0, size[0] as f32, size[1] as f32],
        );
    }

    /// Draws one camera into its part of `target` (`viewport`, in pixels). `slot` keeps its
    /// history apart from other cameras'. Cameras that don't clear (depth only, nothing) are
    /// drawn over what's there.
    pub fn render_camera(
        &mut self,
        target: &mut Target,
        slot: usize,
        view: &View,
        items: &[DrawItem],
        viewport: [f32; 4],
    ) {
        // A flat mirror in view: what it reflects, drawn first (without the mirror).
        let planar = view.planar.as_ref().map(|p| {
            let size = [
                ((viewport[2] * p.scale.clamp(0.25, 1.0)).max(16.0)) as u32,
                ((viewport[3] * p.scale.clamp(0.25, 1.0)).max(16.0)) as u32,
            ];
            let mut t = self
                .planar_target
                .take()
                .filter(|t| t.size == size)
                .unwrap_or_else(|| Target::new(&self.device, size));
            let shown: Vec<DrawItem> = items.iter().filter(|i| i.id != p.mirror).cloned().collect();
            self.render(&mut t, &p.view, &shown);
            let drawn = t.views.first().and_then(Option::as_ref);
            let color = match drawn {
                // softer the higher above the mirror what it reflects is
                Some(vt) if p.blur > 0.0 => {
                    let blur = self
                        .planar_blur
                        .take()
                        .filter(|b| b.size() == vt.internal)
                        .unwrap_or_else(|| planar::PlanarTextures::new(&self.device, vt.internal));
                    let mut encoder = self.device.create_command_encoder(&Default::default());
                    self.planar.run(
                        &self.device,
                        &self.queue,
                        &mut encoder,
                        &blur,
                        &p.view,
                        p.blur,
                        &vt.color,
                        &vt.depth,
                        &self.linear_clamp,
                    );
                    self.queue.submit([encoder.finish()]);
                    let out = blur.out().clone();
                    self.planar_blur = Some(blur);
                    Some(out)
                }
                Some(vt) => Some(vt.color.clone()),
                None => None,
            };
            self.planar_target = Some(t);
            color
        });
        self.planar_view = planar.flatten();
        // Realtime probes due a capture: drawn first (their views have no probes of their own).
        // Gathered apart: each capture draws views of its own, which clear the set.
        let mut fresh = std::collections::HashSet::new();
        let due: Vec<(String, u64, Vec3, u32)> = view
            .probes
            .iter()
            .filter_map(|p| {
                p.realtime
                    .map(|n| (p.key.clone(), n, p.center, p.culling_mask))
            })
            .filter(|(k, n, ..)| self.captured.get(k).map(|c| c.0) != Some(*n))
            .collect();
        for (k, n, center, mask) in due {
            if let Some(t) = self.capture_probe(view, items, center, mask) {
                self.captured.insert(k.clone(), (n, t));
                fresh.insert(k);
            }
        }
        self.fresh_probes = fresh;
        for p in view.probes.iter().filter(|p| p.realtime.is_some()) {
            self.captured_seen.insert(p.key.clone(), self.frame);
        }
        forget_unseen(&mut self.captured, &mut self.captured_seen, self.frame);
        self.frame += 1;
        self.caches.begin_frame(self.frame);
        self.objects.forget_unseen(self.frame);
        let out_size = [viewport[2].max(1.0) as u32, viewport[3].max(1.0) as u32];
        let q = view.quality;
        let ditto = q.upscaler == Upscaler::DittoSr;
        let internal = q.internal_size(out_size);
        while target.views.len() <= slot {
            target.views.push(None);
        }
        self.samples = self.supported_samples(q.msaa);
        let key = (internal, out_size, ditto, self.samples);
        let fresh = !target.views[slot].as_ref().is_some_and(|v| v.key == key);
        if fresh {
            target.views[slot] = Some(ViewTextures::new(
                &self.device,
                internal,
                out_size,
                ditto,
                self.samples,
                &self.depth_resolve.1,
            ));
        }
        let Some(mut vt) = target.views[slot].take() else {
            return;
        };
        self.stage = Some(umbara_assets::profile::scope("Render: View"));
        self.first_view = slot == 0;
        self.headroom = target.hdr.unwrap_or(0.0);
        vt.camera = [view.near, view.far, f32::from(u8::from(view.orthographic))];
        self.draw_view(
            &mut vt,
            view,
            items,
            &target.color_view,
            &target.display_view,
            viewport,
        );
        self.stage = None;
        target.views[slot] = Some(vt);
        self.caches.sweep();
    }

    #[allow(clippy::too_many_lines)]
    fn draw_view(
        &mut self,
        vt: &mut ViewTextures,
        view: &View,
        items: &[DrawItem],
        out_srgb: &wgpu::TextureView,
        out_plain: &wgpu::TextureView,
        viewport: [f32; 4],
    ) {
        let device = self.device.clone();
        let queue = self.queue.clone();
        let q = view.quality;
        let temporal = q.temporal();
        let internal = vt.internal;
        vt.frames += 1;

        {
            let _s = umbara_assets::profile::scope("Render: Prepare Items");
            self.prepare_items(items);
        }
        self.indirect.reset();
        if q.shadow_resolution > 0 && self.shadows.resolution != q.shadow_resolution.max(16) {
            self.shadows = Shadows::new(&device, q.shadow_resolution);
            self.pipelines
                .retain(|(k, _, _, _), _| !matches!(k, PassKind::Shadow | PassKind::ShadowCutout));
        }

        // Jitter: sub-pixel offsets that temporal resolve turns into detail.
        let jitter_px = if temporal {
            let period = if q.upscaler == Upscaler::DittoSr {
                (8.0 * (1.0 / q.render_scale.clamp(0.25, 1.0)).powi(2)).ceil() as u32
            } else {
                8
            };
            lighting::jitter(vt.frames, period)
        } else {
            [0.0, 0.0]
        };
        vt.jitter = jitter_px;
        let jitter_ndc = [
            jitter_px[0] * 2.0 / internal[0] as f32,
            -jitter_px[1] * 2.0 / internal[1] as f32,
        ];
        let proj = Mat4::from_translation(Vec3::new(jitter_ndc[0], jitter_ndc[1], 0.0)) * view.proj;
        let view_proj = proj * view.view;
        let clean = view.view_proj();
        if view.cut {
            vt.prev_view_proj = None;
            vt.history_valid = false;
            if let Some(d) = vt.ditto.as_mut() {
                d.restart();
            }
            if let Some(f) = vt.fog.as_mut() {
                f.restart();
            }
        }
        let prev = vt.prev_view_proj.unwrap_or(clean);
        vt.prev_view_proj = Some(clean);

        // Objects: opaque grouped by material and mesh (instanced), then transparent far to
        // near.
        let sorting = umbara_assets::profile::scope("Render: Cull & Sort");
        let frustum = frustum_planes(clean);
        let bounds: Vec<Bounds> = items.iter().map(item_bounds).collect();
        let mut visible: Vec<bool> = bounds
            .iter()
            .zip(items)
            .map(|(b, it)| !it.shadow_only && sphere_visible(&frustum, b))
            .collect();
        // Occlusion culling: opaque objects in view whose box was hidden in the latest result
        // are left out; every one's box is tested again after the prepass.
        let mut occlusion_tests: Vec<(u64, Vec3, Vec3)> = Vec::new();
        self.occluded = 0;
        // On the GPU, in two phases, where it can be; otherwise tested there and read back.
        let gpu_culling = q.occlusion_culling && self.gpu_culling && self.multi_draw;
        let occlusion_culling = q.occlusion_culling && !gpu_culling;
        if gpu_culling {
            // (What a frame or two ago left out: its counts read back without waiting.)
            vt.cull.collect(&device);
            self.occluded = vt.cull.hidden as usize;
            self.stats.meshlets += vt.cull.meshlets_tested;
            self.stats.meshlets_culled += vt.cull.meshlets_hidden;
        }
        for c in &mut vt.shadow_cull {
            c.collect(&device);
            self.stats.shadow_meshlets += c.meshlets_tested;
            self.stats.shadow_meshlets_culled += c.meshlets_hidden;
        }
        if occlusion_culling {
            vt.occlusion.collect(&device);
            for (i, it) in items.iter().enumerate() {
                if !visible[i] || it.material.blended() || it.id == 0 {
                    continue;
                }
                let (lo, hi) = it.bounds();
                let (lo, hi) = occlusion::world_box(it.model, lo, hi);
                // The camera inside (or at) its box: always drawn.
                let margin = Vec3::splat(view.near * 2.0);
                if view.eye.cmpge(lo - margin).all() && view.eye.cmple(hi + margin).all() {
                    continue;
                }
                let key = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    it.id.hash(&mut h);
                    it.mesh_key.hash(&mut h);
                    h.finish()
                };
                occlusion_tests.push((key, lo, hi));
                if vt.occlusion.hidden.contains(&key) {
                    visible[i] = false;
                    self.occluded += 1;
                }
            }
            // Results of objects not tested now (out of view) are stale: one coming back into
            // view is drawn at once, not left out until a new result comes back.
            let tested: std::collections::HashSet<u64> =
                occlusion_tests.iter().map(|t| t.0).collect();
            vt.occlusion.hidden.retain(|k| tested.contains(k));
        }
        let mut opaque: Vec<usize> = (0..items.len())
            .filter(|&i| !items[i].material.blended())
            .collect();
        // Those in view first, then by material and mesh: what's drawn together has slots
        // side by side, so culling doesn't break a run of instances (those out of view keep
        // slots after them, for shadows).
        // (The same material or mesh, shared: not compared letter by letter.)
        // Unstable: no buffer to allocate, and the same order every frame all the same.
        opaque.sort_unstable_by(|&a, &b| {
            let (x, y) = (&items[a], &items[b]);
            (!visible[a]).cmp(&!visible[b]).then_with(|| {
                let material = if Arc::ptr_eq(&x.material, &y.material) {
                    std::cmp::Ordering::Equal
                } else {
                    x.material.key.cmp(&y.material.key)
                };
                material.then_with(|| {
                    if Arc::ptr_eq(&x.mesh_key, &y.mesh_key) {
                        std::cmp::Ordering::Equal
                    } else {
                        x.mesh_key.cmp(&y.mesh_key)
                    }
                })
            })
        });
        let mut transparent: Vec<usize> = (0..items.len())
            .filter(|&i| items[i].material.blended() && visible[i])
            .collect();
        transparent.sort_unstable_by(|&a, &b| {
            let da = bounds[a].center.distance_squared(view.eye);
            let db = bounds[b].center.distance_squared(view.eye);
            db.total_cmp(&da)
        });
        drop(sorting);
        let packing = umbara_assets::profile::scope("Render: Pack Objects");
        let order: Vec<usize> = opaque.iter().chain(transparent.iter()).copied().collect();
        let mut slot_of = vec![u32::MAX; items.len()];
        let probe_at: Vec<Vec3> = items
            .iter()
            .zip(&bounds)
            .map(|(it, b)| it.probe_anchor.unwrap_or(b.center))
            .collect();
        let probe_choice = probes::choose(&view.probes, &probe_at, q.reflection_probes);
        // The bones, in the items' order (where each skin's are stays put from view to view).
        let (bones, skins) = pack_bones(items);
        let mut instances: Vec<u32> = Vec::with_capacity(order.len());
        let mut record = [0.0f32; OBJECT_FLOATS];
        self.objects.begin_view();
        for (n, &i) in order.iter().enumerate() {
            slot_of[i] = n as u32;
            let it = &items[i];
            let (pa, pb, blend) = probe_choice[i];
            let mirror = view
                .planar
                .as_ref()
                .filter(|p| p.mirror != 0 && p.mirror == it.id)
                .map_or(0.0, |p| p.intensity.max(0.0));
            let wind = view.wind.at(it.model.w_axis.truncate()).to_array();
            let slot = self.objects.slot(it.id, mesh_address(it), self.frame);
            pack_object(
                &mut record,
                self.objects.record(slot),
                it,
                [pa, pb, blend],
                mirror,
                wind,
                skins[i],
            );
            self.objects.set(slot, &record);
            instances.push(slot);
        }
        drop(packing);
        {
            let _s = umbara_assets::profile::scope("Render: Upload Objects");
            self.upload_objects(&bones, &instances);
        }
        let planning = umbara_assets::profile::scope("Render: Batches & Light Plan");
        let opaque_batches = batches(items, &opaque, &slot_of, Some(&visible));
        // What the view's own passes draw, counted as they're recorded.
        let mut main_stats = PassStats::default();
        let material_groups = {
            let mut seen = std::collections::HashSet::new();
            for b in &opaque_batches {
                seen.insert((
                    b.double_sided,
                    pipeline_key(b.shader.as_deref()),
                    &b.material,
                ));
            }
            seen.len() as u32
        };
        // With order-independent transparency, all but additive and transmissive surfaces go
        // into its images.
        let (oit_list, sorted_list): (Vec<usize>, Vec<usize>) =
            transparent.iter().partition(|&&i| {
                let m = &items[i].material;
                q.oit && m.surface != Surface::Additive && !m.transmits()
            });
        let transmits = sorted_list.iter().any(|&i| items[i].material.transmits());
        let transparent_batches = batches(items, &sorted_list, &slot_of, None);
        let oit_batches = batches(items, &oit_list, &slot_of, None);

        // Lights and shadows.
        let casts: Vec<u8> = items
            .iter()
            .map(|i| {
                if i.cast_shadows && !i.material.blended() {
                    i.light_layers
                } else {
                    0
                }
            })
            .collect();
        // The sun's shadows traced through the scene: on hardware that traces rays (its
        // structure follows what moves each frame), once the structure is there.
        let traced_sun = q.ray_tracing
            && q.ray_traced_shadows
            && q.shadow_resolution > 0
            && hwrt::enabled(&device)
            && {
                self.ensure_bvh_soon(items);
                self.scene_bvh.as_ref().is_some_and(|b| b.fits)
            };
        let traced: Vec<bool> = if traced_sun {
            items.iter().map(bvh::traced).collect()
        } else {
            Vec::new()
        };
        let plan = lighting::plan(view, &bounds, &casts, traced_sun.then_some(&traced[..]));
        drop(planning);

        // Off in the graphics settings, or at nothing in the camera's post-processing: skipped.
        let ao_on = q.ambient_occlusion != AmbientOcclusion::Off && view.post.ao_intensity > 0.0;
        // The Wireframe and Overdraw debug views: drawn instead of the lit passes.
        let debug_kind = match view.debug {
            DebugView::Wireframe => Some(PassKind::Wireframe),
            DebugView::Overdraw => Some(PassKind::Overdraw),
            _ => None,
        };
        let (ssr_on, sss_can) = self.lit_passes(view);
        let sss_on = sss_can
            && items
                .iter()
                .any(|i| !i.shadow_only && !i.material.blended() && i.material.scatters());
        let f = frame_uniform(
            view,
            &plan,
            proj,
            view_proj,
            clean,
            prev,
            internal,
            jitter_ndc,
            vt.frames,
            ao_on,
            sss_on,
            self.shadows.resolution,
        );
        queue.write_buffer(&vt.frame_uniform, 0, util::f32s(&f));

        let probe_view = self.probes.update(
            &device,
            &queue,
            &view.probes,
            &self.captured,
            &self.fresh_probes,
        );
        // Its textures (made again when its resolution changes) before the lit pass binds them.
        if ao_on
            && vt
                .ao
                .as_ref()
                .is_none_or(|a| !a.fits(internal, view.post.ao_half))
        {
            vt.ao = Some(ao::AoTextures::new(&device, internal, view.post.ao_half));
        }
        let ao_view = match vt.ao.as_ref().filter(|_| ao_on) {
            Some(a) => a.output().clone(),
            None => self.white.clone(),
        };
        // Reflections' images, before the lit pass draws into them.
        if ssr_on && vt.reflect.is_none() {
            let t = |label| util::view(&util::target(&device, label, internal, util::HDR_FORMAT));
            vt.reflect = Some([t("reflection weight"), t("reflection env")]);
        }
        // Contact shadows of the lights that want them (a channel each); drawn after the
        // prepass, below.
        let wants_contact = !plan.contact.is_empty();
        if wants_contact
            && vt.contact.as_ref().is_none_or(|c| {
                c.output().texture().size().width != internal[0]
                    || c.output().texture().size().height != internal[1]
            })
        {
            vt.contact = Some(contact::ContactTextures::new(&device, internal));
        }
        // Realtime global illumination: traced once more (for the view that updates it), and
        // what the view reads (its last trace: a frame behind; none without it).
        if let Some(gi) = view.realtime_gi
            && gi.update
            && !gi.per_pixel
        {
            self.ensure_bvh_soon(items);
            if let Some(b) = &self.scene_bvh {
                let plan = lighting::plan(view, &[], &[], None);
                let mut data = plan.data.clone();
                if data.is_empty() {
                    data = vec![0.0; lighting::LIGHT_SIZE];
                }
                let bytes = (data.len() * 4) as u64;
                if self.ddgi_lights.as_ref().is_none_or(|b| b.size() < bytes) {
                    self.ddgi_lights = Some(util::storage_buffer(
                        &device,
                        "ddgi lights",
                        bytes.max(1024),
                    ));
                }
                let Some(lights) = &self.ddgi_lights else {
                    unreachable!("just made")
                };
                queue.write_buffer(lights, 0, util::f32s(&data));
                let d = self.ddgi.get_or_insert_with(|| ddgi::Ddgi::new(&device));
                let mut encoder = device.create_command_encoder(&Default::default());
                d.update(
                    &device,
                    &queue,
                    &mut encoder,
                    &gi,
                    b,
                    gi.bounds.unwrap_or(b.bounds),
                    (lights, plan.count),
                    (&self.environment.specular_view, &self.linear_clamp),
                );
                queue.submit([encoder.finish()]);
            }
        }
        // Reflections traced through the scene: its hierarchy for rays kept up to date.
        let rtr_on = ssr_on && q.ray_tracing && view.post.ssr_ray_traced;
        if rtr_on {
            self.ensure_bvh_soon(items);
        }
        // Realtime global illumination per pixel: by this view, once the scene's hierarchy
        // for rays is there (until then, the sky's light). Its light reaches the forward pass
        // where the probes' would.
        let per_pixel_gi = match view.realtime_gi {
            Some(gi) if gi.per_pixel && !view.hdr_only => {
                self.ensure_bvh_soon(items);
                self.scene_bvh.as_ref().is_some_and(|b| b.fits)
            }
            _ => false,
        };
        if per_pixel_gi {
            if vt.restir.as_ref().is_none_or(|t| !t.fits(internal)) {
                vt.restir = Some(restir::PerPixelGi::new(&device, internal));
            }
            self.gi_cache
                .get_or_insert_with(|| restir::GiCache::new(&device))
                .fit(&device, &queue, internal);
        } else {
            vt.restir = None;
        }
        let (ddgi_grid, ddgi_data) =
            match (&self.ddgi, view.realtime_gi, &vt.restir, &self.gi_cache) {
                (_, Some(_), Some(p), Some(c)) => (p.grid().clone(), c.buffer().clone()),
                // Per pixel with no light of its own (a reflection probe's capture): the
                // cache's light the views made.
                (_, Some(gi), None, Some(c)) if gi.per_pixel => {
                    (c.grid(&queue, gi.intensity).clone(), c.buffer().clone())
                }
                (Some(d), Some(gi), None, _) if !gi.per_pixel => {
                    (d.grid_buffer().clone(), d.shown().clone())
                }
                _ => (self.no_ddgi.0.clone(), self.no_ddgi.1.clone()),
            };
        // The pictures its lights shine through.
        let cloud_shadows = lighting::cloud_shadows(view);
        self.cookies
            .update(&device, &queue, &view.cookies, cloud_shadows);
        // The scene's lightmap (white without: nothing reads it then).
        let lightmap_view = match &view.lightmap {
            Some(t) => self.caches.plain_texture(&device, &queue, t),
            None => self.white.clone(),
        };
        let contact_view = match (wants_contact, &vt.contact) {
            (true, Some(c)) => c.output().clone(),
            _ => self.white.clone(),
        };
        // The sky's light it binds: chosen now (another view may have drawn another).
        self.environment
            .choose(&device, &view.environment.sky_key());
        let view_group = util::bind(
            &device,
            &self.view_layout,
            &[
                vt.frame_uniform.as_entire_binding(),
                self.clusters.lights.as_entire_binding(),
                self.clusters.ranges.as_entire_binding(),
                self.clusters.items.as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.shadows.cascades_view),
                wgpu::BindingResource::TextureView(&self.shadows.atlas_view),
                wgpu::BindingResource::Sampler(&self.shadow_cmp),
                self.shadows.tiles.as_entire_binding(),
                self.environment.sky_sh.as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.environment.specular_view),
                wgpu::BindingResource::Sampler(&self.linear_clamp),
                wgpu::BindingResource::TextureView(&ao_view),
                wgpu::BindingResource::TextureView(&probe_view),
                self.probes.buffer().as_entire_binding(),
                wgpu::BindingResource::TextureView(&contact_view),
                wgpu::BindingResource::TextureView(&vt.scene_color),
                wgpu::BindingResource::TextureView(&vt.scene_depth),
                wgpu::BindingResource::TextureView(
                    self.planar_view.as_ref().unwrap_or(&self.white),
                ),
                wgpu::BindingResource::TextureView(&lightmap_view),
                ddgi_grid.as_entire_binding(),
                ddgi_data.as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.cookies.view),
            ],
        );
        let env = &view.environment;
        let hdri_view = match &env.hdri {
            Some(t) if env.sky == SkyMode::Hdri => self.caches.plain_texture(&device, &queue, t),
            _ => self.white.clone(),
        };
        // The physical sky's clouds: drawn at half size before anything that shows the sky.
        let clouds_on = env.sky == SkyMode::Physical
            && env
                .clouds
                .is_some_and(|c| c.coverage > 0.0 && c.density > 0.0)
            && debug_kind.is_none();
        if clouds_on && vt.clouds.as_ref().is_none_or(|c| !c.fits(internal)) {
            vt.clouds = Some(atmosphere::CloudTextures::new(&device, internal));
        }
        let cloud_view = match (&vt.clouds, clouds_on) {
            (Some(c), true) => &c.view,
            _ => &self.atmosphere.no_clouds,
        };
        let hdri_group =
            self.environment
                .hdri_group(&device, &hdri_view, &self.atmosphere, cloud_view);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("umbara frame"),
        });
        if let Some(t) = &mut self.timing {
            t.view_start(&mut encoder);
        }
        self.atmosphere.update(
            &device,
            &queue,
            &mut encoder,
            env,
            view.eye,
            view.time,
            vt.frames,
        );
        if clouds_on && let Some(c) = &vt.clouds {
            self.atmosphere.clouds(
                &device,
                &queue,
                &mut encoder,
                c,
                view.view,
                proj,
                view.eye,
                view.orthographic.then_some(view.forward),
            );
        }
        if cloud_shadows
            && let (Some(sun), Some(c)) = (
                view.lights
                    .iter()
                    .find(|l| l.kind == LightKind::Directional),
                env.clouds,
            )
        {
            self.atmosphere.cloud_shadow(
                &device,
                &queue,
                &mut encoder,
                view.eye,
                sun.direction,
                sun.right,
                c.shadows,
            );
            self.cookies
                .copy_clouds(&mut encoder, &self.atmosphere.shadow);
        }
        self.environment
            .update(&device, &queue, &mut encoder, &view_group, &hdri_group);
        self.clusters.assign(&queue, &mut encoder, view, &plan);
        self.mark(&mut encoder, "Sky & Lights");
        // Realtime light probes, traced once more (their light read back a frame or two late).
        if !view.gi.is_empty() {
            self.ensure_bvh_soon(items);
            let gi = self.gi.get_or_insert_with(|| gi::Gi::new(&device));
            gi.collect(&device);
            if let Some(b) = &self.scene_bvh {
                gi.update(
                    &device,
                    &queue,
                    &mut encoder,
                    &view.gi,
                    b,
                    (&self.clusters.lights, plan.count),
                    (&self.environment.specular_view, &self.linear_clamp),
                );
            }
            self.mark(&mut encoder, "Realtime Light Probes");
        }
        // The view's work recorded so far, made into the GPU's commands on worker threads
        // while the rest is recorded on this one (the shadows, then what's drawn before the
        // opaque pass: most of the frame's draws), submitted in order after it. The GPU does
        // the same work as from one encoder.
        let mut made_apart: Vec<util::Job<Vec<wgpu::CommandBuffer>>> = Vec::new();
        let fresh = || {
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("umbara frame"),
            })
        };
        if q.shadow_resolution > 0 {
            for kind in [PassKind::Shadow, PassKind::ShadowCutout] {
                for ds in [false, true] {
                    self.ensure_pipeline(kind, ds, None);
                }
            }
            // Casters with project shaders: their own (by variant).
            let mut wanted: Vec<(PassKind, bool, u64)> = Vec::new();
            let mut todo: Vec<(PassKind, std::sync::Arc<Material>)> = Vec::new();
            for it in items {
                if let Some(c) = &it.material.custom {
                    let kind = if it.material.surface == Surface::Cutout {
                        PassKind::ShadowCutout
                    } else {
                        PassKind::Shadow
                    };
                    let k = (kind, it.material.double_sided, c.pipeline);
                    if !wanted.contains(&k) {
                        wanted.push(k);
                        todo.push((kind, it.material.clone()));
                    }
                }
            }
            for (kind, m) in todo {
                self.ensure_pipeline(kind, m.double_sided, Some(&m));
            }
            let pipelines = &self.pipelines;
            let caches = &self.caches;
            let object_group = &self.object_group;
            let instances = &self.instances;
            // A caster's pipeline, material and mesh (`None`: not ready).
            let caster = |i: usize| {
                let it = &items[i];
                let (Some(mesh), Some(mat)) = (
                    caches.meshes.get(&*it.mesh_key),
                    caches.materials.get(&it.material.key),
                ) else {
                    return None;
                };
                let kind = if it.material.surface == Surface::Cutout {
                    PassKind::ShadowCutout
                } else {
                    PassKind::Shadow
                };
                let shader = pipeline_key(Some(&it.material));
                let p = pipelines.get(&(kind, it.material.double_sided, shader, 1))?;
                Some((p, mat, mesh))
            };
            // An encoder of their own, made apart with what came before them.
            let mut cast = self.encode_apart.then(|| {
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("umbara shadows"),
                })
            });
            let into = cast.as_mut().unwrap_or(&mut encoder);
            // A tile's casters in slot order, as runs of instances where neighbours share a
            // mesh and a material: each run's first, and how many.
            let runs = |list: &mut Vec<usize>, casters: &[usize]| -> Vec<(usize, u32)> {
                list.clear();
                list.extend_from_slice(casters);
                list.sort_by_key(|&i| slot_of[i]);
                let mut runs = Vec::new();
                let mut k = 0;
                while k < list.len() {
                    let i = list[k];
                    let mut n = 1;
                    while let Some(&j) = list.get(k + n) {
                        if slot_of[j] != slot_of[i] + n as u32
                            || !(Arc::ptr_eq(&items[j].mesh_key, &items[i].mesh_key)
                                || items[j].mesh_key == items[i].mesh_key)
                            || items[j].material.key != items[i].material.key
                        {
                            break;
                        }
                        n += 1;
                    }
                    runs.push((i, n as u32));
                    k += n;
                }
                runs
            };
            let mut list: Vec<usize> = Vec::new();
            // The cascades' runs of big meshes, drawn in meshlets: culled on the GPU first,
            // against the cascade's sides and the light's way. Each: its first caster, its
            // record, its draws' first and how many.
            let mut shadow_parts: Vec<Vec<(usize, u32, u32, u32)>> = Vec::new();
            if self.gpu_culling && self.multi_draw && self.meshlets_shadows {
                let tiles = plan.tiles.len().min(lighting::MAX_CASCADES as usize);
                vt.shadow_cull.resize_with(tiles, Default::default);
                let candidate_count = slot_of.iter().filter(|&&s| s != u32::MAX).count() as u32;
                for (ti, t) in plan.tiles.iter().take(tiles).enumerate() {
                    let mut records = Vec::new();
                    let mut parts = Vec::new();
                    let mut arg_base = 0u32;
                    for (i, n) in t
                        .cascade
                        .map_or_else(Vec::new, |_| runs(&mut list, &t.casters))
                    {
                        let it = &items[i];
                        let Some(mesh) = caches.meshes.get(&*it.mesh_key) else {
                            continue;
                        };
                        let Some(r) = mesh.meshlets.filter(|r| {
                            mesh.count / 3 >= self.meshlet_triangles
                                && n.saturating_mul(r.count) <= MAX_PART_DRAWS
                        }) else {
                            continue;
                        };
                        let margin = it.material.custom.as_ref().map_or(0.0, |c| c.shader.bounds);
                        // A record an instance and a segment of its meshlets.
                        for record in gpu_cull::part_records(
                            slot_of[i],
                            n,
                            mesh.slot.indices(),
                            mesh.slot.base_vertex(),
                            &mut arg_base,
                            gpu_cull::Parts {
                                first: r.first,
                                count: r.count,
                                cones: !it.material.double_sided && margin == 0.0,
                                counted: true,
                            },
                            margin,
                        ) {
                            let draws = gpu_cull::record_draws(&record);
                            parts.push((i, records.len() as u32, record[5], draws));
                            records.push(record);
                        }
                    }
                    let st = &mut vt.shadow_cull[ti];
                    if records.is_empty() {
                        st.count = 0;
                        st.meshlets_tested = 0;
                        st.meshlets_hidden = 0;
                    } else {
                        let input = gpu_cull::CullInput {
                            candidates: instances.clone(),
                            candidate_count,
                            objects: self.objects.buffer.clone(),
                            meshlets: caches.meshlets.buffer.clone(),
                            slots: self.objects.slots(),
                            view_proj: t.view_proj,
                            eye: Vec3::ZERO,
                            near: 0.0,
                            shadow: true,
                        };
                        st.begin(&device, &queue, &input, &records);
                        st.phase_a(&device, &queue, into, &self.cull, &input);
                        st.copy_back(&device, into);
                    }
                    shadow_parts.push(parts);
                }
            }
            // Runs sharing a pipeline, a material and a mesh page as one multi-draw; then the
            // cascade's runs in meshlets, as many draws as their culling wrote.
            let shadow_stats = &mut self.stats.shadows;
            let multi = self.multi_draw;
            let pool = &mut self.indirect;
            let shadow_cull = &vt.shadow_cull;
            let mut draw = |pass: &mut wgpu::RenderPass<'_>,
                            tile: Option<usize>,
                            casters: &[usize]| {
                let parts: &[(usize, u32, u32, u32)] = tile
                    .and_then(|t| shadow_parts.get(t))
                    .map_or(&[], Vec::as_slice);
                let stats = &mut *shadow_stats;
                let mut gather = indirect::Gather::new(multi.then_some((&device, &mut *pool)));
                let mut pipeline: Option<&wgpu::RenderPipeline> = None;
                let mut group: Option<&wgpu::BindGroup> = None;
                let mut page = None;
                let mut objects_set = false;
                for (i, n) in runs(&mut list, casters) {
                    if parts.iter().any(|p| p.0 == i) {
                        continue;
                    }
                    let Some((p, mat, mesh)) = caster(i) else {
                        continue;
                    };
                    let new_pipeline = !pipeline.is_some_and(|q| std::ptr::eq(q, p));
                    let new_group = !group.is_some_and(|g| std::ptr::eq(g, &mat.group));
                    let new_page = page != Some(mesh.slot.page);
                    if new_pipeline || new_group || new_page {
                        gather.flush(pass, stats);
                    }
                    if new_pipeline {
                        pass.set_pipeline(p);
                        pipeline = Some(p);
                        stats.pipelines += 1;
                    }
                    if !objects_set {
                        pass.set_bind_group(1, object_group, &[]);
                        pass.set_vertex_buffer(1, instances.slice(..));
                        objects_set = true;
                        stats.bind_groups += 1;
                        stats.buffers += 1;
                    }
                    if new_group {
                        pass.set_bind_group(2, &mat.group, &[]);
                        group = Some(&mat.group);
                        stats.bind_groups += 1;
                    }
                    if new_page {
                        caches.arena.bind(pass, mesh.slot);
                        page = Some(mesh.slot.page);
                        stats.buffers += 2;
                    }
                    let s = slot_of[i];
                    let a = indirect::args(mesh.slot.indices(), mesh.slot.base_vertex(), s..s + n);
                    gather.draw(pass, a, stats);
                }
                gather.flush(pass, stats);
                let cull = tile.and_then(|t| shadow_cull.get(t));
                let Some((Some(args), Some(tally), Some(out))) =
                    cull.map(|c| (&c.args[0], &c.tally[0], &c.instances))
                else {
                    return;
                };
                if parts.is_empty() {
                    return;
                }
                let draw_count = cull.is_some_and(|c| c.draw_count);
                if !objects_set {
                    pass.set_bind_group(1, object_group, &[]);
                    stats.bind_groups += 1;
                }
                pass.set_vertex_buffer(1, out.slice(..));
                stats.buffers += 1;
                for &(i, r, start, len) in parts {
                    let Some((p, mat, mesh)) = caster(i) else {
                        continue;
                    };
                    if !pipeline.is_some_and(|q| std::ptr::eq(q, p)) {
                        pass.set_pipeline(p);
                        pipeline = Some(p);
                        stats.pipelines += 1;
                    }
                    if !group.is_some_and(|g| std::ptr::eq(g, &mat.group)) {
                        pass.set_bind_group(2, &mat.group, &[]);
                        group = Some(&mat.group);
                        stats.bind_groups += 1;
                    }
                    if page != Some(mesh.slot.page) {
                        caches.arena.bind(pass, mesh.slot);
                        page = Some(mesh.slot.page);
                        stats.buffers += 2;
                    }
                    if draw_count {
                        pass.multi_draw_indexed_indirect_count(
                            args,
                            u64::from(start) * 20,
                            tally,
                            u64::from(r) * 16 + 4,
                            len,
                        );
                    } else {
                        pass.multi_draw_indexed_indirect(args, u64::from(start) * 20, len);
                    }
                    stats.calls += 1;
                    stats.draws += len;
                }
            };
            // What a caster looks like to a shadow map: its mesh (as posed: a skinned mesh
            // changes in place, its revision goes up; one imported again under its key starts
            // its revisions over, told by its size and bounds), material and place. A project shader
            // that moves vertices or reads the time changes with the time.
            let time = view.time;
            let raw_key = |i: usize| {
                use std::hash::{Hash, Hasher};
                let it = &items[i];
                let mut h = std::collections::hash_map::DefaultHasher::new();
                it.mesh_key.hash(&mut h);
                it.mesh.revision.hash(&mut h);
                (it.mesh.positions.len(), it.mesh.indices.len()).hash(&mut h);
                [it.mesh.min.to_array(), it.mesh.max.to_array()]
                    .map(|v| v.map(f32::to_bits))
                    .hash(&mut h);
                // A skinned mesh: as its bones pose it.
                for m in it.skin.iter().flat_map(|s| &s.bones) {
                    for v in m.to_cols_array() {
                        v.to_bits().hash(&mut h);
                    }
                }
                it.material.key.hash(&mut h);
                if let Some(c) = &it.material.custom
                    && (c.shader.has_vertex || c.shader.code.contains("time"))
                {
                    time.to_bits().hash(&mut h);
                }
                for v in it.model.to_cols_array() {
                    v.to_bits().hash(&mut h);
                }
                h.finish()
            };
            // Worked out once a frame per caster: a caster is in many tiles (six a point light).
            let memo: Vec<std::cell::OnceCell<u64>> = (0..items.len())
                .map(|_| std::cell::OnceCell::new())
                .collect();
            let key = |i: usize| *memo[i].get_or_init(|| raw_key(i));
            self.shadows
                .render(&queue, into, &plan, view.time, &mut draw, &key);
            self.mark(into, "Shadows");
            if let Some(cast) = cast {
                let before = std::mem::replace(&mut encoder, fresh());
                made_apart.push(util::Job::spawn(move || {
                    vec![before.finish(), cast.finish()]
                }));
            }
        }

        let main_kind = match (ssr_on, sss_on) {
            (true, true) => PassKind::OpaqueSsrSss,
            (true, false) => PassKind::OpaqueSsr,
            (false, true) => PassKind::OpaqueSss,
            (false, false) => PassKind::Opaque,
        };
        if sss_on && vt.sss.as_ref().is_none_or(|t| !t.fits(internal)) {
            vt.sss = Some(subsurface::SubsurfaceTextures::new(&device, internal));
        }
        for b in &opaque_batches {
            self.ensure_pipeline(PassKind::Prepass, b.double_sided, b.shader.as_deref());
            self.ensure_pipeline(main_kind, b.double_sided, b.shader.as_deref());
        }
        for b in &transparent_batches {
            self.ensure_pipeline(PassKind::Transparent, b.double_sided, b.shader.as_deref());
        }
        for b in &oit_batches {
            self.ensure_pipeline(
                PassKind::TransparentOit,
                b.double_sided,
                b.shader.as_deref(),
            );
        }

        // Occlusion culling on the GPU: a record a drawable opaque batch, gathered into runs
        // that share their state; phase A (what the camera saw last frame) before the prepass.
        let cull_input = gpu_cull::CullInput {
            candidates: self.instances.clone(),
            candidate_count: slot_of.iter().filter(|&&s| s != u32::MAX).count() as u32,
            objects: self.objects.buffer.clone(),
            meshlets: self.caches.meshlets.buffer.clone(),
            slots: self.objects.slots(),
            view_proj,
            eye: view.eye,
            near: view.near,
            shadow: false,
        };
        let culled: Option<Vec<CullGroup>> = (gpu_culling && debug_kind.is_none()).then(|| {
            let mut records: Vec<gpu_cull::Record> = Vec::new();
            let mut groups: Vec<CullGroup> = Vec::new();
            let mut last: Option<(&str, bool, Option<u64>, u32)> = None;
            let mut arg_base = 0u32;
            for (k, b) in opaque_batches.iter().enumerate() {
                let Some(mesh) = self.caches.meshes.get(&*b.mesh).filter(|m| m.count > 0) else {
                    continue;
                };
                if !self.caches.materials.contains_key(&b.material) {
                    continue;
                }
                let key = (
                    b.material.as_str(),
                    b.double_sided,
                    pipeline_key(b.shader.as_deref()),
                    mesh.slot.page,
                );
                // As far as its shader may move its vertices.
                let margin = b
                    .shader
                    .as_ref()
                    .and_then(|m| m.custom.as_ref())
                    .map_or(0.0, |c| c.shader.bounds);
                // Big meshes in meshlets (not too many instances of them).
                let parts = mesh
                    .meshlets
                    .filter(|r| {
                        self.meshlets_main
                            && mesh.count / 3 >= self.meshlet_triangles
                            && b.count.saturating_mul(r.count) <= MAX_PART_DRAWS
                    })
                    .map(|r| gpu_cull::Parts {
                        first: r.first,
                        count: r.count,
                        cones: !b.double_sided && margin == 0.0,
                        counted: true,
                    });
                if let Some(parts) = parts {
                    // A record an instance and a segment of its meshlets: a group each.
                    for record in gpu_cull::part_records(
                        b.first,
                        b.count,
                        mesh.slot.indices(),
                        mesh.slot.base_vertex(),
                        &mut arg_base,
                        parts,
                        margin,
                    ) {
                        let draws = gpu_cull::record_draws(&record);
                        groups.push(CullGroup {
                            batch: k,
                            start: record[5],
                            len: draws,
                            parts: Some(records.len() as u32),
                        });
                        records.push(record);
                    }
                    // (The next record starts a group of its own.)
                    last = None;
                    continue;
                }
                let record = gpu_cull::record(
                    b.first,
                    b.count,
                    mesh.slot.indices(),
                    mesh.slot.base_vertex(),
                    arg_base,
                    gpu_cull::Parts::default(),
                    margin,
                );
                match groups.last_mut() {
                    Some(g) if last == Some(key) && g.parts.is_none() => g.len += 1,
                    _ => groups.push(CullGroup {
                        batch: k,
                        start: arg_base,
                        len: 1,
                        parts: None,
                    }),
                }
                last = Some(key);
                arg_base += 1;
                records.push(record);
            }
            vt.cull.begin(&device, &queue, &cull_input, &records);
            vt.cull
                .phase_a(&device, &queue, &mut encoder, &self.cull, &cull_input);
            groups
        });
        // Prepass: depth, normals and roughness, motion.
        self.environment.ensure_sky_motion(&device, self.samples);
        let keep = culled.is_some();
        {
            // With MSAA: into the multisampled images, normals and motion resolved into the
            // view's as the pass ends.
            let ms = vt.msaa.as_ref();
            let flat_normal = wgpu::Color {
                r: 0.0,
                g: 0.0,
                b: 1.0,
                a: 1.0,
            };
            let colors = match ms {
                // (Kept for phase B's prepass with culling on the GPU.)
                Some(m) => [
                    resolved_kept(
                        &m.normal,
                        &vt.normal,
                        wgpu::LoadOp::Clear(flat_normal),
                        keep,
                    ),
                    resolved_kept(
                        &m.velocity,
                        &vt.velocity,
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        keep,
                    ),
                ],
                None => [
                    color_attachment(&vt.normal, wgpu::LoadOp::Clear(flat_normal)),
                    color_attachment(&vt.velocity, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)),
                ],
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("prepass"),
                color_attachments: &colors,
                depth_stencil_attachment: depth_attachment(
                    ms.map_or(&vt.depth, |m| &m.depth),
                    wgpu::LoadOp::Clear(1.0),
                ),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &view_group, &[]);
            pass.set_bind_group(1, &self.object_group, &[]);
            pass.set_vertex_buffer(1, self.instances.slice(..));
            match &culled {
                Some(groups) => draw_culled(
                    &mut pass,
                    &opaque_batches,
                    groups,
                    PassKind::Prepass,
                    self.samples,
                    &self.pipelines,
                    &self.caches,
                    &vt.cull,
                    0,
                    &mut main_stats,
                ),
                None => draw_batches(
                    &mut pass,
                    &opaque_batches,
                    PassKind::Prepass,
                    self.samples,
                    &self.pipelines,
                    &self.caches,
                    &mut main_stats,
                    self.multi_draw.then_some((&device, &mut self.indirect)),
                ),
            }
            // Behind it all: the camera's turning.
            if let Some(p) = self.environment.sky_motion(self.samples) {
                pass.set_pipeline(p);
                pass.set_bind_group(0, &view_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        // Its depth, one sample a pixel, for what reads it after.
        if let Some(m) = &vt.msaa {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth resolve"),
                color_attachments: &[],
                depth_stencil_attachment: depth_attachment(&vt.depth, wgpu::LoadOp::Clear(1.0)),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.depth_resolve.0);
            pass.set_bind_group(0, &m.depth_group, &[]);
            pass.draw(0..3, 0..1);
        }
        // Phase B: the rest tested against what phase A drew, those that show drawn too.
        if let Some(groups) = &culled
            && let Some((size, levels, pyramid)) = vt.occlusion.build_pyramid(
                &device,
                &mut encoder,
                &self.occlusion,
                &vt.depth,
                internal,
            )
        {
            vt.cull.set_pyramid(&queue, &cull_input, size, levels);
            vt.cull
                .phase_b(&device, &mut encoder, &self.cull, &cull_input, &pyramid);
            vt.cull.copy_back(&device, &mut encoder);
            let ms = vt.msaa.as_ref();
            let load = wgpu::LoadOp::Load;
            let colors = match ms {
                Some(m) => [
                    resolved_attachment(&m.normal, &vt.normal, load),
                    resolved_attachment(&m.velocity, &vt.velocity, load),
                ],
                None => [
                    color_attachment(&vt.normal, load),
                    color_attachment(&vt.velocity, load),
                ],
            };
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("prepass (shown since)"),
                    color_attachments: &colors,
                    depth_stencil_attachment: depth_attachment(
                        ms.map_or(&vt.depth, |m| &m.depth),
                        wgpu::LoadOp::Load,
                    ),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_bind_group(0, &view_group, &[]);
                pass.set_bind_group(1, &self.object_group, &[]);
                draw_culled(
                    &mut pass,
                    &opaque_batches,
                    groups,
                    PassKind::Prepass,
                    self.samples,
                    &self.pipelines,
                    &self.caches,
                    &vt.cull,
                    1,
                    &mut main_stats,
                );
            }
            if let Some(m) = &vt.msaa {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("depth resolve"),
                    color_attachments: &[],
                    depth_stencil_attachment: depth_attachment(&vt.depth, wgpu::LoadOp::Clear(1.0)),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.depth_resolve.0);
                pass.set_bind_group(0, &m.depth_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.mark(&mut encoder, "Prepass");
        if occlusion_culling {
            vt.occlusion.test(
                &device,
                &queue,
                &mut encoder,
                &self.occlusion,
                &vt.depth,
                internal,
                view_proj,
                &occlusion_tests,
            );
            self.mark(&mut encoder, "Occlusion Culling");
        }
        if ao_on && let Some(ao_textures) = vt.ao.as_mut() {
            self.ao.run(
                &device,
                &queue,
                &mut encoder,
                ao_textures,
                &q,
                &view.post,
                view,
                &vt.depth,
                &vt.normal,
                &self.blue_noise,
                temporal,
            );
            self.mark(&mut encoder, "Ambient Occlusion");
        }
        // The sun's shadows traced, for the contact shadows' pass to put in its channel.
        let sun_traced = match (
            traced_sun,
            self.scene_bvh.as_ref(),
            plan.contact.iter().find(|c| c.traced),
        ) {
            (true, Some(bvh), Some(sun)) => {
                let pipelines = self
                    .rtshadow
                    .get_or_insert_with(|| rtshadow::RtShadowPipelines::new(&device));
                if vt.rtshadow.as_ref().is_none_or(|t| !t.fits(internal)) {
                    vt.rtshadow = Some(rtshadow::RtShadowTextures::new(&device, internal));
                }
                vt.rtshadow.as_mut().map(|t| {
                    pipelines.run(
                        &device,
                        &queue,
                        &mut encoder,
                        t,
                        view,
                        &rtshadow::RtShadowInput {
                            sun: rtshadow::TracedSun {
                                direction: sun.direction,
                                size: sun.size,
                            },
                            bvh,
                            depth: &vt.depth,
                            normals: &vt.normal,
                            velocity: &vt.velocity,
                            noise: &self.blue_noise,
                        },
                    );
                    t.output().clone()
                })
            }
            _ => {
                vt.rtshadow = None;
                None
            }
        };
        if sun_traced.is_some() {
            self.mark(&mut encoder, "Ray-Traced Shadows");
        }
        // Per-pixel global illumination, for the opaque pass to read.
        if let (Some(t), Some(cache), Some(bvh), Some(gi)) = (
            vt.restir.as_mut(),
            self.gi_cache.as_mut(),
            self.scene_bvh.as_ref(),
            view.realtime_gi,
        ) {
            let pipelines = self
                .restir
                .get_or_insert_with(|| restir::RestirPipelines::new(&device));
            pipelines.run(
                &device,
                &queue,
                &mut encoder,
                t,
                cache,
                view,
                &restir::GiInput {
                    bvh,
                    lights: (&self.clusters.lights, plan.count),
                    sky: (&self.environment.specular_view, &self.linear_clamp),
                    depth: &vt.depth,
                    normals: &vt.normal,
                    velocity: &vt.velocity,
                    noise: &self.blue_noise,
                    intensity: gi.intensity,
                    hardware: hwrt::enabled(&device),
                },
            );
            self.mark(&mut encoder, "Global Illumination");
        }
        if let (true, Some(c)) = (wants_contact, &vt.contact) {
            self.contact.run(
                &device,
                &queue,
                &mut encoder,
                c,
                &contact::ContactInput {
                    proj,
                    view: view.view,
                    lights: &plan.contact,
                    frame: vt.frames,
                    jitter: temporal,
                    depth: &vt.depth,
                    noise: &self.blue_noise,
                    sun: sun_traced.as_ref().unwrap_or(&self.white),
                },
            );
            self.mark(&mut encoder, "Contact Shadows");
        }
        // Particles: born and moved (colliding with this frame's depth), sorted.
        let particle_view = {
            let sun = view
                .lights
                .iter()
                .find(|l| l.kind == LightKind::Directional);
            particles::ParticleView {
                view_proj,
                clean_view_proj: clean,
                eye: view.eye,
                sun_dir: sun.map_or(Vec3::NEG_Y, |l| l.direction.normalize_or(Vec3::NEG_Y)),
                sun_color: sun.map_or(Vec3::ZERO, |l| l.color),
                ambient: view.environment.ambient_color * view.environment.ambient_intensity,
                depth: &vt.depth,
                depth_size: internal,
            }
        };
        let particle_draw = if view.particles.is_empty() {
            None
        } else {
            self.particles.simulate(
                &device,
                &queue,
                &mut encoder,
                &mut vt.particles,
                &view.particles,
                &particle_view,
            );
            self.particles
                .camera(&device, &queue, &mut vt.particles, &particle_view);
            // Their pictures and meshes, ready.
            let mut textures = std::collections::HashMap::new();
            for d in &view.particles {
                if let Some(t) = &d.texture {
                    let view = self.caches.scene_texture(&device, &queue, t);
                    textures.insert(d.id, (view, self.caches.texture_sampler(&device, t)));
                }
                if let ParticleLook::Mesh(key, mesh) = &d.look {
                    self.caches.mesh(&device, &queue, key, mesh);
                }
            }
            let groups =
                self.particles
                    .draw_groups(&device, &vt.particles, &view.particles, &textures);
            self.mark(&mut encoder, "Particles: Simulation");
            Some(groups)
        };
        // The prepass and what reads it, made apart.
        if self.encode_apart {
            let prepass = std::mem::replace(&mut encoder, fresh());
            made_apart.push(util::Job::spawn(move || vec![prepass.finish()]));
        }
        let overlay = matches!(view.clear, Clear::DepthOnly | Clear::Nothing);
        let clear_color = match view.clear {
            Clear::Color(c) => wgpu::Color {
                r: f64::from(c.x),
                g: f64::from(c.y),
                b: f64::from(c.z),
                a: 1.0,
            },
            Clear::Sky => wgpu::Color::BLACK,
            _ => wgpu::Color::TRANSPARENT,
        };
        let clear_color = if debug_kind.is_some() {
            wgpu::Color::BLACK
        } else {
            clear_color
        };
        // The debug views' pipelines, edges and a material to bind (they don't read it).
        let debug_group = match debug_kind {
            Some(kind) => {
                for ds in [false, true] {
                    self.ensure_pipeline(kind, ds, None);
                }
                if kind == PassKind::Wireframe {
                    for it in items {
                        self.caches
                            .mesh_edges(&device, &queue, &it.mesh_key, &it.mesh);
                    }
                }
                let plain = Material {
                    key: "umbara:debug".into(),
                    ..Default::default()
                };
                self.caches.material(&device, &queue, &plain, None);
                self.caches
                    .materials
                    .get("umbara:debug")
                    .map(|m| m.group.clone())
            }
            None => None,
        };
        // With MSAA, the sky and grid are drawn with the opaque objects (into the same
        // multisampled image); without, after the reflections.
        let samples = self.samples;
        if samples > 1 {
            let _ = self.environment.sky_and_grid(&device, samples);
        }
        {
            let ms = vt.msaa.as_ref();
            let mut colors = vec![attach(
                &vt.color,
                ms.map(|m| &m.color),
                wgpu::LoadOp::Clear(clear_color),
            )];
            if ssr_on && let Some([weight, env]) = vt.reflect.as_ref() {
                colors.push(attach(
                    weight,
                    ms.map(|m| &m.weight),
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                ));
                colors.push(attach(
                    env,
                    ms.map(|m| &m.env),
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                ));
            }
            if let Some(t) = vt.sss.as_ref().filter(|_| sss_on) {
                for v in [&t.light, &t.profile] {
                    colors.push(attach(
                        v,
                        None,
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    ));
                }
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("opaque"),
                color_attachments: &colors,
                depth_stencil_attachment: depth_attachment(
                    ms.map_or(&vt.depth, |m| &m.depth),
                    wgpu::LoadOp::Load,
                ),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &view_group, &[]);
            pass.set_bind_group(1, &self.object_group, &[]);
            pass.set_vertex_buffer(1, self.instances.slice(..));
            match (debug_kind, &debug_group) {
                (Some(kind), Some(group)) => {
                    let all: Vec<&Batch> = opaque_batches
                        .iter()
                        .chain(&transparent_batches)
                        .chain(&oit_batches)
                        .collect();
                    draw_debug(
                        &mut pass,
                        &all,
                        kind,
                        samples,
                        &self.pipelines,
                        &self.caches,
                        group,
                        &mut main_stats,
                    );
                }
                _ => match &culled {
                    Some(groups) => {
                        for phase in 0..2 {
                            draw_culled(
                                &mut pass,
                                &opaque_batches,
                                groups,
                                main_kind,
                                samples,
                                &self.pipelines,
                                &self.caches,
                                &vt.cull,
                                phase,
                                &mut main_stats,
                            );
                        }
                        pass.set_vertex_buffer(1, self.instances.slice(..));
                    }
                    None => draw_batches(
                        &mut pass,
                        &opaque_batches,
                        main_kind,
                        samples,
                        &self.pipelines,
                        &self.caches,
                        &mut main_stats,
                        self.multi_draw.then_some((&device, &mut self.indirect)),
                    ),
                },
            }
            if ms.is_some() && !ssr_on {
                let (sky, grid) = self.environment.sky_and_grid(&device, samples);
                if view.clear == Clear::Sky && debug_kind.is_none() {
                    pass.set_pipeline(sky);
                    pass.set_bind_group(1, &hdri_group, &[]);
                    pass.draw(0..3, 0..1);
                }
                if view.grid.is_some() {
                    pass.set_pipeline(grid);
                    pass.draw(0..6, 0..1);
                }
            }
        }
        self.mark(&mut encoder, "Opaque");
        // Light under surfaces that scatter it, spread as far as it goes there.
        if let Some(t) = vt.sss.as_ref().filter(|_| sss_on) {
            self.subsurface.run(
                &device,
                &queue,
                &mut encoder,
                t,
                &vt.depth,
                &vt.color,
                proj,
                view.orthographic,
            );
            self.mark(&mut encoder, "Subsurface Scattering");
        }
        // Light bouncing off what's on screen, added before reflections show it.
        match view.post.ssgi.filter(|_| debug_kind.is_none()) {
            Some(g) => {
                if vt
                    .ssgi
                    .as_ref()
                    .is_none_or(|t| !t.fits(internal, g.divisor))
                {
                    vt.ssgi = Some(ssgi::SsgiTextures::new(&device, internal, g.divisor));
                }
                if let Some(t) = vt.ssgi.as_mut() {
                    self.ssgi.run(
                        &device,
                        &queue,
                        &mut encoder,
                        t,
                        &view_group,
                        view,
                        &g,
                        &vt.depth,
                        &vt.normal,
                        &vt.color,
                        &self.blue_noise,
                    );
                    self.mark(&mut encoder, "Global Illumination");
                }
            }
            None => vt.ssgi = None,
        }
        // Reflections replace part of the environment's: traced through the scene once its
        // hierarchy for rays is there, otherwise through the screen.
        let traced = rtr_on
            .then_some(())
            .and(self.scene_bvh.as_ref().filter(|b| b.fits));
        if let Some(bvh) = traced {
            let pipelines = self
                .rtr
                .get_or_insert_with(|| rtr::RtrPipelines::new(&device));
            if vt.rtr.as_ref().is_none_or(|t| !t.fits(internal)) {
                vt.rtr = Some(rtr::RtrTextures::new(&device, internal));
            }
            if let (Some(t), Some([weight, env])) = (&mut vt.rtr, vt.reflect.as_ref()) {
                pipelines.run(
                    &device,
                    &queue,
                    &mut encoder,
                    t,
                    view,
                    &rtr::RtrScene {
                        bvh,
                        lights: (&self.clusters.lights, plan.count),
                        ddgi: (&ddgi_grid, &ddgi_data),
                        sky: (&self.environment.specular_view, &self.linear_clamp),
                        noise: &self.blue_noise,
                    },
                    &rtr::RtrTargets {
                        depth: &vt.depth,
                        normals: &vt.normal,
                        color: &vt.color,
                        weight,
                        env,
                    },
                );
            }
            self.mark(&mut encoder, "Reflections");
        } else if ssr_on && let Some([weight, env]) = vt.reflect.as_ref() {
            let textures = vt
                .ssr
                .get_or_insert_with(|| ssr::SsrTextures::new(&device, internal));
            self.ssr.run(
                &device,
                &queue,
                &mut encoder,
                textures,
                view,
                &vt.depth,
                &vt.normal,
                &vt.color,
                weight,
                env,
                &self.blue_noise,
            );
            self.mark(&mut encoder, "Reflections");
        }
        // The sky behind, and the editor's grid (with MSAA, drawn above unless reflections
        // needed their own targets: then here, one sample a pixel).
        if vt.msaa.is_none() || ssr_on {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sky"),
                color_attachments: &[color_attachment(&vt.color, wgpu::LoadOp::Load)],
                depth_stencil_attachment: depth_attachment(&vt.depth, wgpu::LoadOp::Load),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &view_group, &[]);
            if view.clear == Clear::Sky && debug_kind.is_none() {
                pass.set_pipeline(&self.environment.sky_pipeline);
                pass.set_bind_group(1, &hdri_group, &[]);
                pass.draw(0..3, 0..1);
            }
            if view.grid.is_some() {
                pass.set_pipeline(&self.environment.grid_pipeline);
                pass.draw(0..6, 0..1);
            }
        }
        self.mark(&mut encoder, "Sky");
        // Decals over the opaque objects (before transparent ones, which they don't land on).
        if !view.decals.is_empty() {
            let mut textures = std::collections::HashMap::new();
            for (i, d) in view.decals.iter().enumerate() {
                if let Some(t) = &d.texture {
                    textures.insert(i, self.caches.scene_texture(&device, &queue, t));
                }
            }
            self.decals.run(
                &device,
                &queue,
                &mut encoder,
                &view.decals,
                &textures,
                &self.white,
                &self.linear_clamp,
                &view_group,
                &vt.depth,
                &vt.normal,
                &vt.color,
            );
            self.mark(&mut encoder, "Decals");
        }
        // What transparent shaders see behind them: the opaque scene as it is now.
        // (those blended in any order too).
        let reads_scene = transparent_batches.iter().chain(&oit_batches).any(|b| {
            b.shader
                .as_ref()
                .and_then(|m| m.custom.as_ref())
                .is_some_and(|c| c.shader.reads_scene)
        }) || transmits;
        if reads_scene {
            let size = wgpu::Extent3d {
                width: internal[0],
                height: internal[1],
                depth_or_array_layers: 1,
            };
            encoder.copy_texture_to_texture(
                vt.color.texture().as_image_copy(),
                vt.scene_color.texture().as_image_copy(),
                size,
            );
            encoder.copy_texture_to_texture(
                vt.depth.texture().as_image_copy(),
                vt.scene_depth.texture().as_image_copy(),
                size,
            );
            // Rough transmission reads it blurred: its smaller levels.
            if transmits {
                self.scene_levels
                    .run(&device, &mut encoder, &vt.scene_levels, internal);
            }
        }
        if debug_kind.is_none() && !oit_batches.is_empty() {
            if vt.oit.as_ref().is_none_or(|t| !t.fits(internal)) {
                vt.oit = Some(oit::OitTextures::new(&device, internal));
            }
            if let Some(t) = &vt.oit {
                let clear = |view, c: f64| {
                    Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: c,
                                g: c,
                                b: c,
                                a: c,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })
                };
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("transparent (order-independent)"),
                    color_attachments: &[clear(&t.accum, 0.0), clear(&t.reveal, 1.0)],
                    depth_stencil_attachment: depth_attachment(&vt.depth, wgpu::LoadOp::Load),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_bind_group(0, &view_group, &[]);
                pass.set_bind_group(1, &self.object_group, &[]);
                pass.set_vertex_buffer(1, self.instances.slice(..));
                draw_batches(
                    &mut pass,
                    &oit_batches,
                    PassKind::TransparentOit,
                    samples,
                    &self.pipelines,
                    &self.caches,
                    &mut main_stats,
                    self.multi_draw.then_some((&device, &mut self.indirect)),
                );
                drop(pass);
                self.oit.run(&device, &mut encoder, t, &vt.color);
            }
        }
        if debug_kind.is_none() && (!transparent_batches.is_empty() || particle_draw.is_some()) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("transparent"),
                color_attachments: &[color_attachment(&vt.color, wgpu::LoadOp::Load)],
                depth_stencil_attachment: depth_attachment(&vt.depth, wgpu::LoadOp::Load),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &view_group, &[]);
            pass.set_bind_group(1, &self.object_group, &[]);
            pass.set_vertex_buffer(1, self.instances.slice(..));
            draw_batches(
                &mut pass,
                &transparent_batches,
                PassKind::Transparent,
                samples,
                &self.pipelines,
                &self.caches,
                &mut main_stats,
                self.multi_draw.then_some((&device, &mut self.indirect)),
            );
            if let Some(groups) = &particle_draw {
                let (meshes, arena) = (&self.caches.meshes, &self.caches.arena);
                self.particles.draw(
                    &mut pass,
                    &vt.particles,
                    &view.particles,
                    groups,
                    &|key: &str| meshes.get(key).map(|m| (arena, m.slot)),
                );
            }
            drop(pass);
            self.mark(&mut encoder, "Transparent");
        }
        // The path traced view: drawn over all of it, as the paths found it.
        if view.debug == DebugView::PathTraced {
            fresh_bvh(&device, &queue, &mut self.path_bvh, items);
            let pt = self
                .path
                .get_or_insert_with(|| pathtrace::PathTracer::new(&device));
            // One too big for the GPU's buffers: the scene as it's lit, untraced.
            if let Some(b) = self.path_bvh.as_ref().filter(|b| b.fits) {
                pt.run(
                    &device,
                    &queue,
                    &mut encoder,
                    view,
                    b,
                    internal,
                    (&self.clusters.lights, plan.count, &plan.data),
                    (&self.environment.specular_view, &self.linear_clamp),
                    &vt.color,
                );
            }
            self.mark(&mut encoder, "Path Tracing");
        }
        // Volumetric fog over all of it (transparent objects too), still in HDR.
        if volumetric::wanted(&view.post) && !overlay {
            let steps = view.post.fog_steps;
            if vt.fog.as_ref().is_none_or(|f| !f.fits(internal, steps)) {
                vt.fog = Some(volumetric::VolumetricTextures::new(
                    &device, internal, steps,
                ));
            }
            if let Some(f) = vt.fog.as_mut() {
                self.volumetric.run(
                    &device,
                    &queue,
                    &mut encoder,
                    f,
                    &view_group,
                    &vt.depth,
                    &vt.color,
                    &self.linear_clamp,
                    view,
                    vt.frames,
                    &self.blue_noise,
                );
                self.mark(&mut encoder, "Volumetric Fog");
            }
        }
        // God rays: the sun's light across the image, around what's in front of it.
        if godrays::wanted(&view.post) && !overlay {
            if vt.godrays.as_ref().is_none_or(|g| !g.fits(internal)) {
                vt.godrays = Some(godrays::GodRaysTextures::new(&device, internal));
            }
            if let Some(g) = vt.godrays.as_mut() {
                self.godrays.run(
                    &device,
                    &queue,
                    &mut encoder,
                    g,
                    view,
                    &vt.depth,
                    &vt.color,
                    &self.linear_clamp,
                );
                self.mark(&mut encoder, "God Rays");
            }
        }

        self.stats.main.add(&main_stats);
        self.stats.views += 1;
        self.stats.material_groups += material_groups;
        self.stats.occluded += self.occluded as u32;
        self.stats.objects_written += self.objects.take_written();
        // Only the HDR image read (a mirror's, a probe face's): none of what follows.
        if view.hdr_only {
            self.submit_view(encoder, made_apart, vt);
            return;
        }

        // Temporal resolve: TAA at the internal size, or DittoSR up to the output's.
        let (scene, scene_size) = if q.upscaler == Upscaler::DittoSr {
            let Some(dt) = vt.ditto.as_mut() else {
                return;
            };
            self.ditto.run(
                &device,
                &queue,
                &mut encoder,
                dt,
                &vt.color,
                &vt.depth,
                &vt.velocity,
                jitter_px,
                q.sharpness,
                view,
            );
            (dt.output().clone(), vt.post.size)
        } else if q.anti_aliasing == AntiAliasing::Taa {
            let history = vt.history.get_or_insert_with(|| {
                let t =
                    |label| util::view(&util::target(&device, label, internal, util::HDR_FORMAT));
                [t("history a"), t("history b")]
            });
            let i = vt.history_index;
            let first = !vt.history_valid;
            self.post.taa(
                &device,
                &queue,
                &mut encoder,
                &vt.taa_params,
                &vt.color,
                &history[1 - i],
                &vt.velocity,
                &vt.depth,
                &history[i],
                internal,
                first,
                (q.taa_history, q.taa_clip),
            );
            vt.history_valid = true;
            vt.history_index = 1 - i;
            (history[i].clone(), internal)
        } else {
            vt.history_valid = false;
            (vt.color.clone(), internal)
        };
        if temporal {
            self.mark(&mut encoder, "Temporal");
        }
        let aa = if q.upscaler == Upscaler::DittoSr && q.anti_aliasing == AntiAliasing::Taa {
            AntiAliasing::None
        } else {
            q.anti_aliasing
        };
        // Depth of field and motion blur, on the HDR image.
        let scene = if lens::LensPipeline::wanted(&view.post) {
            self.lens.run(
                &device,
                &queue,
                &mut encoder,
                &mut vt.lens,
                &scene,
                scene_size,
                &vt.depth,
                &vt.velocity,
                view,
            )
        } else {
            scene
        };
        if lens::LensPipeline::wanted(&view.post) {
            self.mark(&mut encoder, "Depth of Field & Motion Blur");
        }
        // The project's post-processing shaders, still in HDR.
        let scene = self.run_effects(&mut encoder, vt, view, scene, scene_size);
        if !view.effects.is_empty() {
            self.mark(&mut encoder, "Custom Effects");
        }
        let input = PostInput {
            scene: &scene,
            uv_scale: [1.0, 1.0],
            scene_size,
            post: &view.post,
            bloom: q.bloom,
            aa,
            dt: view.dt,
            viewport,
            overlay,
            first: self.first_view,
            point: q.upscaler == Upscaler::Point,
            headroom: self.headroom,
        };
        self.post.run(
            &device,
            &queue,
            &mut encoder,
            &mut vt.post,
            &input,
            out_srgb,
            out_plain,
        );
        self.mark(&mut encoder, "Post-processing");
        self.submit_view(encoder, made_apart, vt);
    }

    /// Submits a view's commands: those recorded apart first, then `encoder`'s.
    fn submit_view(
        &mut self,
        encoder: wgpu::CommandEncoder,
        made_apart: Vec<util::Job<Vec<wgpu::CommandBuffer>>>,
        vt: &mut ViewTextures,
    ) {
        {
            let _s = umbara_assets::profile::scope("Render: Queue Submit");
            // The draws' arguments, before the commands that read them.
            self.indirect.upload(&self.queue);
            let after = encoder.finish();
            let mut all: Vec<wgpu::CommandBuffer> = made_apart
                .into_iter()
                .filter_map(util::Job::join)
                .flatten()
                .collect();
            all.push(after);
            self.queue.submit(all);
        }
        vt.occlusion.after_submit();
        vt.cull.after_submit();
        for c in &mut vt.shadow_cull {
            c.after_submit();
        }
        if let Some(g) = &mut self.gi {
            g.after_submit();
        }
    }

    /// The realtime light probes' latest light read back (27 numbers a probe), by group.
    pub fn gi_results(&self) -> std::collections::HashMap<u64, Vec<f32>> {
        self.gi.as_ref().map(gi::Gi::results).unwrap_or_default()
    }

    /// Draws `view`'s post-processing shaders over `scene` (of `size` pixels), one after the
    /// other; returns the image the last drew (or `scene`, without any).
    fn run_effects(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        vt: &mut ViewTextures,
        view: &View,
        scene: wgpu::TextureView,
        size: [u32; 2],
    ) -> wgpu::TextureView {
        use umbara_assets::shader::Stage;
        let device = self.device.clone();
        let queue = self.queue.clone();
        let mut effects: Vec<&PostEffect> = Vec::new();
        for e in &view.effects {
            let Some(c) = e.material.custom.as_ref() else {
                continue;
            };
            if e.weight <= 0.0 || c.shader.stage != Stage::Post {
                continue;
            }
            if !self.custom.contains_key(&c.key) && custom::check_cached(&c.shader).is_ok() {
                self.custom
                    .insert(c.key, custom::CustomGpu::new(&device, &c.shader));
            }
            let Some(gpu) = self.custom.get(&c.key) else {
                continue;
            };
            self.caches
                .material(&device, &queue, &e.material, Some(&gpu.layout));
            if !self.post_pipelines.contains_key(&c.pipeline)
                && let Some(module) = &gpu.post
            {
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("post effect"),
                    bind_group_layouts: &[Some(&self.post_layout), Some(&gpu.layout)],
                    immediate_size: 0,
                });
                let constants: Vec<(&str, f64)> =
                    c.constants.iter().map(|(n, v)| (n.as_str(), *v)).collect();
                let options = wgpu::PipelineCompilationOptions {
                    constants: &constants,
                    ..Default::default()
                };
                let p = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("post effect"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some("vs_fullscreen"),
                        compilation_options: options.clone(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some("fs_post"),
                        compilation_options: options,
                        targets: &[Some(wgpu::ColorTargetState {
                            format: util::HDR_FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
                self.post_pipelines.insert(c.pipeline, p);
            }
            effects.push(e);
        }
        if effects.is_empty() {
            return scene;
        }
        if vt.fx.as_ref().is_none_or(|(_, s)| *s != size) {
            let t = || {
                util::view(&util::target(
                    &device,
                    "post effect",
                    size,
                    util::HDR_FORMAT,
                ))
            };
            vt.fx = Some(([t(), t()], size));
        }
        while vt.fx_params.len() < effects.len() {
            vt.fx_params
                .push(util::uniform(&device, "post effect params", 48));
        }
        let Some((targets, _)) = &vt.fx else {
            return scene;
        };
        let mut input = scene;
        // The images drawn into take turns by effects drawn, not by place in the list: one
        // left out mustn't make the next read and write the same image.
        let mut drawn = 0;
        for (i, e) in effects.iter().enumerate() {
            let Some(c) = e.material.custom.as_ref() else {
                continue;
            };
            let (Some(p), Some(mat)) = (
                self.post_pipelines.get(&c.pipeline),
                self.caches.materials.get(&e.material.key),
            ) else {
                continue;
            };
            let (w, h) = (size[0] as f32, size[1] as f32);
            let params = [
                w,
                h,
                1.0 / w,
                1.0 / h,
                view.time,
                e.weight.clamp(0.0, 1.0),
                view.near.max(0.01),
                view.far,
                if view.orthographic { 1.0 } else { 0.0 },
                0.0,
                0.0,
                0.0,
            ];
            queue.write_buffer(&vt.fx_params[i], 0, util::f32s(&params));
            let group = util::bind(
                &device,
                &self.post_layout,
                &[
                    vt.fx_params[i].as_entire_binding(),
                    util::tex(&input),
                    util::tex(&vt.depth),
                    wgpu::BindingResource::Sampler(&self.linear_clamp),
                ],
            );
            let out = &targets[drawn % 2];
            drawn += 1;
            util::draw_fullscreen(
                encoder,
                p,
                &[&group, &mat.group],
                out,
                wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                None,
            );
            input = out.clone();
        }
        input
    }

    /// Starts timing the GPU's work on `target` (every view drawn into it until `end_timing`),
    /// each pass on its own.
    pub fn begin_timing(&mut self, target: &mut Target) {
        self.stats = DrawStats::default();
        let timer = target
            .timer
            .get_or_insert_with(|| timer::GpuTimer::new(&self.device, &self.queue));
        if let Some(mut t) = timer.take() {
            t.begin(&self.device, &self.queue);
            self.timing = Some(t);
        }
    }

    /// What the frame recorded since `begin_timing` asked the GPU to draw (all its views).
    pub fn stats(&self) -> DrawStats {
        self.stats
    }

    pub fn end_timing(&mut self, target: &mut Target) {
        target.stats = self.stats;
        if let Some(mut t) = self.timing.take() {
            t.end(&self.device, &self.queue);
            target.timer = Some(Some(t));
        }
    }

    /// In the frame's `encoder`, after a pass: the GPU's work since the last mark was `label`,
    /// and the CPU's (encoding it) too.
    fn mark(&mut self, encoder: &mut wgpu::CommandEncoder, label: &'static str) {
        if let Some(t) = &mut self.timing {
            t.mark(encoder, label);
        }
        if let Some(s) = self.stage.take() {
            s.rename(label);
            drop(s);
            self.stage = Some(umbara_assets::profile::scope("Render: View"));
        }
    }

    /// What's under pixel `at` (in pixels of a `size` image) seen from `view`: the item's id,
    /// or `None` for nothing.
    pub fn pick(
        &mut self,
        view: &View,
        items: &[DrawItem],
        size: [u32; 2],
        at: [u32; 2],
    ) -> Option<u32> {
        let device = self.device.clone();
        let queue = self.queue.clone();
        self.prepare_items(items);
        let (bones, skins) = pack_bones(items);
        let mut instances: Vec<u32> = Vec::with_capacity(items.len());
        let mut record = [0.0f32; OBJECT_FLOATS];
        self.objects.begin_view();
        for (i, it) in items.iter().enumerate() {
            let slot = self.objects.slot(it.id, mesh_address(it), self.frame);
            let had = self.objects.record(slot);
            let at = [-1.0, -1.0, 0.0];
            pack_object(&mut record, had, it, at, 0.0, [0.0; 4], skins[i]);
            self.objects.set(slot, &record);
            instances.push(slot);
        }
        self.upload_objects(&bones, &instances);
        let order: Vec<usize> = (0..items.len()).collect();
        let slots: Vec<u32> = (0..items.len() as u32).collect();
        let list = batches(items, &order, &slots, None);
        for b in &list {
            self.ensure_pipeline(PassKind::Pick, b.double_sided, b.shader.as_deref());
        }
        let size = [size[0].max(1), size[1].max(1)];
        let ids = util::texture(
            &device,
            "pick",
            size,
            1,
            1,
            wgpu::TextureFormat::R32Uint,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let depth = util::texture(
            &device,
            "pick depth",
            size,
            1,
            1,
            util::DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let frame = util::uniform(&device, "frame", FRAME_SIZE);
        let plan = lighting::plan(
            &View {
                lights: Vec::new(),
                ..view.clone()
            },
            &[],
            &[],
            None,
        );
        let vp = view.view_proj();
        let f = frame_uniform(
            view,
            &plan,
            view.proj,
            vp,
            vp,
            vp,
            size,
            [0.0, 0.0],
            1,
            false,
            false,
            self.shadows.resolution,
        );
        queue.write_buffer(&frame, 0, util::f32s(&f));
        let probe_view = self.probes.update(
            &device,
            &queue,
            &[],
            &self.captured,
            &std::collections::HashSet::new(),
        );
        let group = util::bind(
            &device,
            &self.view_layout,
            &[
                frame.as_entire_binding(),
                self.clusters.lights.as_entire_binding(),
                self.clusters.ranges.as_entire_binding(),
                self.clusters.items.as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.shadows.cascades_view),
                wgpu::BindingResource::TextureView(&self.shadows.atlas_view),
                wgpu::BindingResource::Sampler(&self.shadow_cmp),
                self.shadows.tiles.as_entire_binding(),
                self.environment.sky_sh.as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.environment.specular_view),
                wgpu::BindingResource::Sampler(&self.linear_clamp),
                wgpu::BindingResource::TextureView(&self.white),
                wgpu::BindingResource::TextureView(&probe_view),
                self.probes.buffer().as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.white),
                wgpu::BindingResource::TextureView(&self.white),
                wgpu::BindingResource::TextureView(&self.no_depth),
                wgpu::BindingResource::TextureView(&self.white),
                wgpu::BindingResource::TextureView(&self.white),
                self.no_ddgi.0.as_entire_binding(),
                self.no_ddgi.1.as_entire_binding(),
                wgpu::BindingResource::TextureView(&self.cookies.view),
            ],
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let ids_view = util::view(&ids);
            let depth_view = util::view(&depth);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pick"),
                color_attachments: &[color_attachment(
                    &ids_view,
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                )],
                depth_stencil_attachment: depth_attachment(&depth_view, wgpu::LoadOp::Clear(1.0)),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &group, &[]);
            pass.set_bind_group(1, &self.object_group, &[]);
            pass.set_vertex_buffer(1, self.instances.slice(..));
            draw_batches(
                &mut pass,
                &list,
                PassKind::Pick,
                1,
                &self.pipelines,
                &self.caches,
                &mut PassStats::default(),
                None,
            );
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pick readback"),
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let x = at[0].min(size[0] - 1);
        let y = at[1].min(size[1] - 1);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &ids,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .ok()?;
        let data = buffer.get_mapped_range(..).ok()?;
        let id = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        (id != 0).then_some(id)
    }

    /// Copies a target back to the CPU, as RGBA rows (for tests and screenshots): its SDR
    /// picture, opaque (drawn for HDR output, its alpha held how much brighter to show it).
    pub fn read_pixels(&self, target: &Target) -> Option<ImageData> {
        let img = self.read_texture(&target.color, target.size)?;
        Some(opaque_if_hdr(target, img))
    }

    /// Frame generation: keeps the frame just drawn into `target` and makes images between the
    /// frame drawn before it and this one, at each of `ts` (0 the one before, 1 this one: 0.5
    /// halfway; three at most), from both images and the motion its first camera saw, all in
    /// one submission. Returns how many it made: none for the first frame, nor after the
    /// target or its first camera changed size, nor after a frame drawn without keeping it
    /// ([`Target::forget_generated`]). [`Renderer::present_generated`] shows them,
    /// [`Renderer::read_generated`] reads them back.
    pub fn generate_frames_at(&mut self, target: &mut Target, ts: &[f32]) -> usize {
        let Target {
            size,
            color,
            display_view,
            views,
            fg,
            ..
        } = target;
        let Some(vt) = views.first().and_then(Option::as_ref) else {
            return 0;
        };
        let field = vt.internal;
        if !fg.as_ref().is_some_and(|f| f.fits(*size, field)) {
            *fg = Some(framegen::FrameGenState::new(&self.device, *size, field));
        }
        let Some(fg) = fg.as_mut() else {
            return 0;
        };
        let device = &self.device;
        let pipes = self
            .framegen
            .get_or_insert_with(|| framegen::FrameGenPipelines::new(device));
        let input = framegen::FrameGenInput {
            depth: &vt.depth,
            velocity: &vt.velocity,
            near: vt.camera[0],
            far: vt.camera[1],
            orthographic: vt.camera[2] > 0.5,
        };
        pipes.run(
            &self.device,
            &self.queue,
            fg,
            color,
            display_view,
            &input,
            ts,
        )
    }

    /// [`Renderer::generate_frames_at`] for `multiplier` times the frames drawn (2 to 4): the
    /// images evenly between the two frames (1/3 and 2/3 for 3).
    pub fn generate_frames(&mut self, target: &mut Target, multiplier: u32) -> usize {
        let n = multiplier.clamp(1, framegen::MAX_IMAGES as u32 + 1);
        let ts: Vec<f32> = (1..n).map(|k| k as f32 / n as f32).collect();
        self.generate_frames_at(target, &ts)
    }

    /// The `i`th image (0 the earliest) [`Renderer::generate_frames_at`] made last for
    /// `target`, as RGBA rows.
    pub fn read_generated(&self, target: &Target, i: usize) -> Option<ImageData> {
        let (texture, ..) = target.fg.as_ref()?.output(i)?;
        let img = self.read_texture(texture, target.size)?;
        Some(opaque_if_hdr(target, img))
    }

    fn read_texture(&self, texture: &wgpu::Texture, size: [u32; 2]) -> Option<ImageData> {
        let [w, h] = size;
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .ok()?;
        let data = buffer.get_mapped_range(..).ok()?;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let start = (y * row) as usize;
            rgba.extend_from_slice(data.get(start..start + (w * 4) as usize)?);
        }
        Some(ImageData {
            width: w,
            height: h,
            rgba,
            bc: None,
            hdr: Vec::new(),
        })
    }
}

impl Renderer {
    /// The motion its first camera saw in `target`'s latest frame: how far each pixel moved
    /// since the frame before (in uv, x then y), at the camera's internal size, row by row;
    /// and that size.
    pub fn read_motion(&self, target: &Target) -> Option<(Vec<[f32; 2]>, [u32; 2])> {
        let vt = target.views.first()?.as_ref()?;
        let texture = vt.velocity.texture();
        let [w, h] = [texture.width(), texture.height()];
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("motion readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .ok()?;
        let data = buffer.get_mapped_range(..).ok()?;
        // Half floats.
        let half = |b: &[u8]| {
            let h = u16::from_le_bytes([b[0], b[1]]);
            let (sign, exp, frac) = (h >> 15, (h >> 10) & 31, f32::from(h & 1023));
            let v = match exp {
                0 => frac * 2f32.powi(-24),
                31 => f32::INFINITY,
                e => (1.0 + frac / 1024.0) * 2f32.powi(i32::from(e) - 15),
            };
            if sign == 1 { -v } else { v }
        };
        let mut out = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let i = (y * row + x * 4) as usize;
                let px = data.get(i..i + 4)?;
                out.push([half(&px[0..2]), half(&px[2..4])]);
            }
        }
        Some((out, [w, h]))
    }
}

/// What an upscaler was handed in a camera's latest frame, at its internal size: for testing
/// upscalers offline ([`Renderer::read_upscaler_inputs`]).
pub struct UpscalerInputs {
    /// The internal size.
    pub size: [u32; 2],
    /// The scene's colour before any post-processing, linear, RGBA half floats, row by row.
    pub color: Vec<u8>,
    /// The depth as drawn (0 near, 1 far), 32-bit floats.
    pub depth: Vec<u8>,
    /// The motion (uv - the previous uv), RG half floats.
    pub velocity: Vec<u8>,
    /// The projection's jitter, internal pixels (the sample at p + 0.5 stands for p + 0.5 - jitter).
    pub jitter: [f32; 2],
}

impl Renderer {
    /// A texture's texels, `bpp` bytes each, rows tightly packed (`aspect`: a depth texture's).
    fn read_raw(
        &self,
        texture: &wgpu::Texture,
        bpp: u32,
        aspect: wgpu::TextureAspect,
    ) -> Option<Vec<u8>> {
        let [w, h] = [texture.width(), texture.height()];
        let row = (w * bpp).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("raw readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(5)),
            })
            .ok()?;
        let data = buffer.get_mapped_range(..).ok()?;
        let mut out = Vec::with_capacity((w * h * bpp) as usize);
        for y in 0..h {
            let start = (y * row) as usize;
            out.extend_from_slice(data.get(start..start + (w * bpp) as usize)?);
        }
        Some(out)
    }

    /// What its first camera's upscaler was handed in `target`'s latest frame: the scene's colour,
    /// depth and motion at the internal size, and the jitter.
    pub fn read_upscaler_inputs(&self, target: &Target) -> Option<UpscalerInputs> {
        let vt = target.views.first()?.as_ref()?;
        let all = wgpu::TextureAspect::All;
        Some(UpscalerInputs {
            size: vt.internal,
            color: self.read_raw(vt.color.texture(), 8, all)?,
            depth: self.read_raw(vt.depth.texture(), 4, wgpu::TextureAspect::DepthOnly)?,
            velocity: self.read_raw(vt.velocity.texture(), 4, all)?,
            jitter: vt.jitter,
        })
    }
}

/// What a material's pipelines are kept by besides the pass: its project shader and variant.
fn pipeline_key(m: Option<&Material>) -> Option<u64> {
    m.and_then(|m| m.custom.as_ref()).map(|c| c.pipeline)
}

/// Realtime probes' captures no view has had for [`CAPTURES_KEPT`] frames (the probe deleted,
/// its scene left) let go of.
fn forget_unseen<V>(
    captured: &mut std::collections::HashMap<String, V>,
    seen: &mut std::collections::HashMap<String, u64>,
    frame: u64,
) {
    if !frame.is_multiple_of(64) {
        return;
    }
    seen.retain(|_, at| frame.saturating_sub(*at) < CAPTURES_KEPT);
    captured.retain(|k, _| seen.contains_key(k));
}

/// See [`forget_unseen`]: views are drawn several times a frame (probes' faces, mirrors).
const CAPTURES_KEPT: u64 = 4096;

/// What an item is drawn with, by address (for [`objects::ObjectTable::slot`]).
fn mesh_address(it: &DrawItem) -> usize {
    Arc::as_ptr(&it.mesh_key) as *const u8 as usize
}

/// The skinned items' bones (this frame's, then the last frame's, 16 floats each), in the
/// items' order, and where each item's are: (first, count), (0, 0) for none.
fn pack_bones(items: &[DrawItem]) -> (Vec<f32>, Vec<(u32, u32)>) {
    let mut bones = Vec::new();
    let skins = items
        .iter()
        .map(|it| match &it.skin {
            Some(s) if !s.bones.is_empty() => {
                let first = (bones.len() / 16) as u32;
                for m in &s.bones {
                    bones.extend_from_slice(&m.to_cols_array());
                }
                for (i, m) in s.bones.iter().enumerate() {
                    bones.extend_from_slice(&s.prev.get(i).unwrap_or(m).to_cols_array());
                }
                (first, s.bones.len() as u32)
            }
            _ => (0, 0),
        })
        .collect();
    (bones, skins)
}

/// An item's record in the objects' table, into `out`. `had`: its slot's record as it was
/// (its normals' matrix used again if it hasn't moved).
/// `probes`: the two reflection probes it's lit by and the blend between them.
/// `mirror`: above 0, it's the view's planar reflection's mirror, reflecting it that strong.
/// `wind`: the view's wind where it stands ([`Wind::at`]).
/// `skin`: where its bones are ([`pack_bones`]).
fn pack_object(
    out: &mut objects::Record,
    had: &[f32],
    it: &DrawItem,
    probes: [f32; 3],
    mirror: f32,
    wind: [f32; 4],
    skin: (u32, u32),
) {
    let model = it.model.to_cols_array();
    out[..16].copy_from_slice(&model);
    if had[..16] == model {
        out[16..32].copy_from_slice(&had[16..32]);
    } else {
        out[16..32].copy_from_slice(&it.model.inverse().transpose().to_cols_array());
    }
    out[32..48].copy_from_slice(&it.prev_model.to_cols_array());
    out[48..52].copy_from_slice(&it.tint);
    let shadows = if it.receive_shadows { 1.0 } else { 0.0 };
    out[52..56].copy_from_slice(&[probes[0], probes[1], probes[2], shadows]);
    out[56..60].copy_from_slice(&[
        f32::from_bits(it.id),
        f32::from_bits(skin.0),
        f32::from_bits(skin.1),
        // Bit 0: decals land on it; bit 1: its back faces lit as its front; bits 8 to 15: its
        // light layers.
        f32::from_bits(
            u32::from(it.receive_decals)
                | u32::from(it.material.same_back_faces) << 1
                | u32::from(it.light_layers) << 8,
        ),
    ]);
    // The light probes round it: nine colours, the first's w saying there are; the second's
    // w, whether it's a mirror.
    let sh = &mut out[60..96];
    sh.fill(0.0);
    if let Some(l) = &it.light {
        for (k, c) in l.as_chunks::<3>().0.iter().enumerate() {
            sh[k * 4..k * 4 + 3].copy_from_slice(c);
        }
        sh[3] = 1.0;
    }
    sh[7] = mirror;
    // Its lightmap's place (the third to sixth colours' w), the seventh's w saying it has one.
    if let Some(r) = it.lightmap {
        for (k, v) in r.iter().enumerate() {
            sh[(k + 2) * 4 + 3] = *v;
        }
        sh[6 * 4 + 3] = 1.0;
    }
    out[96..100].copy_from_slice(&wind);
    let (lo, hi) = it.bounds();
    let (lo, hi) = occlusion::world_box(it.model, lo, hi);
    // As far as its shader may move its vertices.
    let moved = Vec3::splat(it.material.custom.as_ref().map_or(0.0, |c| c.shader.bounds));
    let (lo, hi) = (lo - moved, hi + moved);
    out[100..108].copy_from_slice(&[lo.x, lo.y, lo.z, 0.0, hi.x, hi.y, hi.z, 0.0]);
}

fn item_bounds(i: &DrawItem) -> Bounds {
    let (lo, hi) = i.bounds();
    let c = (lo + hi) * 0.5;
    let r = (hi - lo).length() * 0.5;
    // Its largest scale: its axes' lengths (no rotation or determinant worked out).
    let s = max_scale(&i.model);
    // As far as its shader may move its vertices.
    let moved = i.material.custom.as_ref().map_or(0.0, |c| c.shader.bounds);
    Bounds {
        center: i.model.transform_point3(c),
        radius: r * s + moved,
    }
}

/// A matrix's largest scale: what `to_scale_rotation_translation` gives, the largest of its
/// (unsigned) scales, without the rest.
fn max_scale(m: &Mat4) -> f32 {
    m.x_axis
        .truncate()
        .length()
        .max(m.y_axis.truncate().length())
        .max(m.z_axis.truncate().length())
}

/// Runs of `list` (in object-slot order) that share a mesh and a material: one instanced
/// draw each. With `visible`, what's out of view is left out.
fn batches(
    items: &[DrawItem],
    list: &[usize],
    slot_of: &[u32],
    visible: Option<&[bool]>,
) -> Vec<Batch> {
    let mut out: Vec<Batch> = Vec::new();
    for &i in list {
        if visible.is_some_and(|v| !v[i]) {
            continue;
        }
        let it = &items[i];
        let slot = slot_of[i];
        if let Some(b) = out.last_mut()
            && b.mesh == it.mesh_key
            && b.material == it.material.key
            && b.first + b.count == slot
        {
            b.count += 1;
            continue;
        }
        out.push(Batch {
            mesh: it.mesh_key.clone(),
            material: it.material.key.clone(),
            first: slot,
            count: 1,
            double_sided: it.material.double_sided,
            shader: it.material.custom.is_some().then(|| it.material.clone()),
        });
    }
    out
}

/// The frame's uniforms, as `structs.wgsl` lays them out.
#[allow(clippy::too_many_arguments)]
fn frame_uniform(
    view: &View,
    plan: &lighting::LightPlan,
    proj: Mat4,
    view_proj: Mat4,
    clean: Mat4,
    prev: Mat4,
    internal: [u32; 2],
    jitter_ndc: [f32; 2],
    frames: u64,
    ao_on: bool,
    subsurface: bool,
    shadow_res: u32,
) -> Vec<f32> {
    let q = &view.quality;
    let env = &view.environment;
    let (_, slice_factor) = Clusters::slicing(view);
    let height = view.eye.y.abs().max(1.0);
    let grid_step = 10f32.powf((height / 4.0).max(1.0).log10().floor());
    let grid_reach = (height * 14.0).max(grid_step * 60.0);
    let (sky_mode, sky_tint) = match env.sky {
        SkyMode::Procedural => (0.0, env.sky_tint),
        SkyMode::Gradient => (1.0, env.sky_tint),
        SkyMode::Hdri => (if env.hdri.is_some() { 2.0 } else { 0.0 }, env.sky_tint),
        SkyMode::Color => (3.0, env.sky_color),
        SkyMode::Physical => (4.0, env.sky_tint),
    };
    let (fog_mode, fog) = match env.fog {
        Some(f) => (
            match f.mode {
                FogMode::Linear => 1.0,
                FogMode::Exponential => 2.0,
                FogMode::ExponentialSquared => 3.0,
            },
            f,
        ),
        None => (
            0.0,
            Fog {
                mode: FogMode::Linear,
                color: Vec3::ZERO,
                density: 0.0,
                start: 0.0,
                end: 1.0,
            },
        ),
    };
    let v4 = |v: Vec3, w: f32| v.extend(w).to_array();
    let mut f: Vec<f32> = Vec::with_capacity((FRAME_SIZE / 4) as usize);
    for m in [
        view.view,
        proj,
        view_proj,
        view_proj.inverse(),
        clean,
        prev,
        view.view.inverse(),
        proj.inverse(),
    ] {
        f.extend_from_slice(&m.to_cols_array());
    }
    f.extend_from_slice(&v4(view.eye, if view.orthographic { 1.0 } else { 0.0 }));
    f.extend_from_slice(&v4(view.forward.normalize_or(Vec3::NEG_Z), 0.0));
    f.extend_from_slice(&[
        internal[0] as f32,
        internal[1] as f32,
        1.0 / internal[0] as f32,
        1.0 / internal[1] as f32,
    ]);
    f.extend_from_slice(&[jitter_ndc[0], jitter_ndc[1], 0.0, 0.0]);
    f.extend_from_slice(&[view.near.max(0.01), view.far, view.time, frames as f32]);
    f.extend_from_slice(&[
        lighting::CLUSTERS[0] as f32,
        lighting::CLUSTERS[1] as f32,
        lighting::CLUSTERS[2] as f32,
        slice_factor,
    ]);
    f.extend_from_slice(&[
        plan.directional as f32,
        plan.count as f32,
        plan.cascades as f32,
        plan.shadow_distance,
    ]);
    f.extend_from_slice(&plan.cascade_splits);
    f.extend_from_slice(&[
        match env.ambient {
            AmbientMode::Sky => 0.0,
            AmbientMode::Gradient => 1.0,
            AmbientMode::Color => 2.0,
        },
        env.ambient_intensity,
        env.reflection_intensity,
        environment::SPECULAR_MIPS as f32,
    ]);
    f.extend_from_slice(&v4(env.ambient_color, 1.0));
    f.extend_from_slice(&[sky_mode, env.atmosphere, env.sun_size, env.hdri_rotation]);
    f.extend_from_slice(&v4(sky_tint, 1.0));
    f.extend_from_slice(&v4(env.ground, 1.0));
    f.extend_from_slice(&v4(env.gradient_top, 1.0));
    f.extend_from_slice(&v4(env.gradient_horizon, 1.0));
    f.extend_from_slice(&v4(env.gradient_bottom, 1.0));
    f.extend_from_slice(&v4(env.sun.0.normalize_or(Vec3::NEG_Y), env.hdri_exposure));
    f.extend_from_slice(&v4(env.sun.1, 1.0));
    f.extend_from_slice(&[fog_mode, fog.density, fog.start, fog.end]);
    f.extend_from_slice(&v4(fog.color, 1.0));
    f.extend_from_slice(&[
        grid_step,
        grid_reach,
        view.grid.unwrap_or(0.0),
        if ao_on { 1.0 } else { 0.0 },
    ]);
    f.extend_from_slice(&[
        // Soft shadows' width (0: every shadow hard).
        if q.soft_shadows {
            q.shadow_softness.clamp(0.25, 4.0)
        } else {
            0.0
        },
        view.probes.len() as f32,
        1.0 / shadow_res.max(1) as f32,
        if q.ssr && view.post.ssr_intensity > 0.0 {
            1.0
        } else {
            0.0
        },
    ]);
    f.extend_from_slice(&[
        f32::from(view.debug as u8),
        f32::from(u8::from(subsurface)),
        0.0,
        0.0,
    ]);
    f.extend_from_slice(&view.clip_plane.to_array());
    f
}

/// The six planes of a view's frustum (inside: dot ≥ 0).
fn frustum_planes(vp: Mat4) -> [Vec4; 6] {
    let r = [vp.row(0), vp.row(1), vp.row(2), vp.row(3)];
    let planes = [
        r[3] + r[0],
        r[3] - r[0],
        r[3] + r[1],
        r[3] - r[1],
        r[2],
        r[3] - r[2],
    ];
    planes.map(|p| p / p.truncate().length().max(1e-6))
}

fn sphere_visible(planes: &[Vec4; 6], b: &Bounds) -> bool {
    planes
        .iter()
        .all(|p| p.truncate().dot(b.center) + p.w >= -b.radius)
}

/// A filtered probe read back: each mip's six faces.
/// A panorama's six cube faces (+X, -X, +Y, -Y, +Z, -Z), each as a probe's camera draws it
/// (`size` square, rows top to bottom, half floats), looking up the panorama as the sky does
/// its HDRI.
fn panorama_faces(image: &ImageData, size: u32) -> Vec<Vec<u16>> {
    let (w, h) = (image.width as usize, image.height as usize);
    let texel = |x: usize, y: usize| -> Vec4 {
        let i = (y.min(h - 1) * w + x % w) * 4;
        Vec4::new(
            half_to_f32(image.hdr[i]),
            half_to_f32(image.hdr[i + 1]),
            half_to_f32(image.hdr[i + 2]),
            1.0,
        )
    };
    // Bilinear, wrapping round the horizon.
    let sample = |d: Vec3| -> Vec4 {
        let u = d.x.atan2(-d.z) / std::f32::consts::TAU + 0.5;
        let v = d.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
        let fx = u * w as f32 - 0.5;
        let fy = (v * h as f32 - 0.5).max(0.0);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let x0 = (x0 as isize).rem_euclid(w as isize) as usize;
        let y0 = y0 as usize;
        let a = texel(x0, y0).lerp(texel(x0 + 1, y0), tx);
        let b = texel(x0, y0 + 1).lerp(texel(x0 + 1, y0 + 1), tx);
        a.lerp(b, ty)
    };
    // As capture_probe's cameras look: where, and their up.
    let faces = [
        (Vec3::X, Vec3::Y),
        (Vec3::NEG_X, Vec3::Y),
        (Vec3::Y, Vec3::NEG_Z),
        (Vec3::NEG_Y, Vec3::Z),
        (Vec3::Z, Vec3::Y),
        (Vec3::NEG_Z, Vec3::Y),
    ];
    let n = size as usize;
    faces
        .iter()
        .map(|&(dir, up)| {
            let right = dir.cross(up).normalize();
            let up = right.cross(dir);
            let mut out = Vec::with_capacity(n * n * 4);
            for y in 0..n {
                for x in 0..n {
                    let sx = (x as f32 + 0.5) / n as f32 * 2.0 - 1.0;
                    let sy = 1.0 - (y as f32 + 0.5) / n as f32 * 2.0;
                    let c = sample((dir + right * sx + up * sy).normalize());
                    out.extend(c.to_array().map(post::half_bits));
                }
            }
            out
        })
        .collect()
}

/// A half float's value.
fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let mant = f32::from(h & 0x3ff);
    sign * match exp {
        0 => mant * 2f32.powi(-24),
        31 => f32::INFINITY,
        _ => (1.0 + mant / 1024.0) * 2f32.powi(exp - 15),
    }
}

fn read_probe(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    filtered: &wgpu::Texture,
) -> Option<probes::ProbeImage> {
    let mut encoder = device.create_command_encoder(&Default::default());
    // Read back: each mip's six faces, rows padded to the copy alignment.
    let mips = environment::SPECULAR_MIPS;
    let mut buffers = Vec::new();
    for mip in 0..mips {
        let s = (environment::SPECULAR_SIZE >> mip).max(1);
        let row = (s * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe readback"),
            size: u64::from(row) * u64::from(s) * 6,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: filtered,
                mip_level: mip,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(s),
                },
            },
            wgpu::Extent3d {
                width: s,
                height: s,
                depth_or_array_layers: 6,
            },
        );
        buffers.push((buffer, s, row));
    }
    queue.submit([encoder.finish()]);
    for (b, _, _) in &buffers {
        b.map_async(wgpu::MapMode::Read, .., |_| {});
    }
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .ok()?;
    let mut data: Vec<u16> = Vec::with_capacity(probes::ProbeImage::expected_len(
        environment::SPECULAR_SIZE,
        mips,
    ));
    for (b, s, row) in &buffers {
        let bytes = b.get_mapped_range(..).ok()?;
        for face in 0..6u32 {
            for y in 0..*s {
                let start = ((face * s + y) * row) as usize;
                let line = bytes.get(start..start + (*s * 8) as usize)?;
                data.extend(
                    line.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| u16::from_le_bytes(*c)),
                );
            }
        }
    }
    Some(probes::ProbeImage {
        size: environment::SPECULAR_SIZE,
        mips,
        data,
    })
}

/// `have` made (again) from `items` when they changed since it was made.
fn fresh_bvh(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    have: &mut Option<pathtrace::GpuBvh>,
    items: &[DrawItem],
) {
    pathtrace::refresh(device, queue, have, items);
}

/// An image read from `target`, opaque where it was drawn for HDR output (its alpha held how
/// much brighter to show each pixel).
fn opaque_if_hdr(target: &Target, mut img: ImageData) -> ImageData {
    if target.hdr.is_some() {
        for p in img.rgba.chunks_mut(4) {
            p[3] = 255;
        }
    }
    img
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;

    /// `len` bytes of `buffer` from `offset`, read back (it must allow copying from).
    pub(crate) fn read_buffer(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        offset: u64,
        len: u64,
    ) -> Vec<u8> {
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test readback"),
            size: len,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(buffer, offset, &staging, 0, len);
        queue.submit([encoder.finish()]);
        staging.map_async(wgpu::MapMode::Read, .., |_| {});
        let _ = device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(10)),
        });
        let Ok(bytes) = staging.get_mapped_range(..) else {
            return Vec::new();
        };
        bytes.to_vec()
    }

    /// One GPU test at a time: a dozen devices made at once in parallel tests have hung the
    /// driver (every test spinning, none finishing). Held for the test's length.
    pub(crate) fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
        static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
        GPU.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A device for a test, and the GPU to itself while the guard lives. One device serves
    /// every test: making one per test took most of their time.
    pub(crate) fn device() -> Option<(
        wgpu::Device,
        wgpu::Queue,
        std::sync::MutexGuard<'static, ()>,
    )> {
        static SHARED: std::sync::OnceLock<Option<(wgpu::Device, wgpu::Queue)>> =
            std::sync::OnceLock::new();
        let gpu = gpu_lock();
        let (device, queue) = SHARED
            .get_or_init(|| {
                let instance =
                    wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
                let adapter =
                    pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
                // As the engine asks for its devices: the adapter's bigger limits.
                let limits = gpu::limits(&adapter.limits());
                // And its features: multi-draws (their CPU fallback tested apart).
                let features = adapter.features()
                    & (wgpu::Features::INDIRECT_FIRST_INSTANCE
                        | wgpu::Features::MULTI_DRAW_INDIRECT_COUNT);
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    required_limits: limits,
                    required_features: features,
                    ..Default::default()
                }))
                .ok()
            })
            .clone()?;
        Some((device, queue, gpu))
    }

    pub(crate) fn red_cube_view() -> (View, Vec<DrawItem>) {
        let eye = Vec3::new(0.0, 0.0, 3.0);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(Mat4::from_translation(-eye), proj, false, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::new(0.0, 0.0, -1.0),
            color: Vec3::splat(3.0),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: None,
            layers: u8::MAX,
            cookie: None,
        });
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.02);
        view.quality.bloom = false;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        let Some(cube) = umbara_assets::mesh::builtin("cube") else {
            unreachable!()
        };
        let material = Arc::new(Material {
            key: "red".into(),
            base_color: [1.0, 0.0, 0.0, 1.0],
            smoothness: 0.2,
            ..Default::default()
        });
        let item = DrawItem {
            mesh_key: "builtin:cube".into(),
            mesh: cube,
            material,
            model: Mat4::IDENTITY,
            prev_model: Mat4::IDENTITY,
            tint: [1.0; 4],
            cast_shadows: true,
            receive_shadows: true,
            receive_decals: true,
            id: 7,
            skin: None,
            light: None,
            lightmap: None,
            shadow_only: false,
            layer: 0,
            light_layers: u8::MAX,
            probe_anchor: None,
        };
        (view, vec![item])
    }

    /// A pixel's direction (the sky's) and a point at a depth (fog, decals), as the shaders
    /// work them out from the frame's matrices, single precision, with the camera far from the
    /// world's origin (a circuit 470 m out): within a twentieth of a pixel of the exact ones,
    /// however it moves. Through the inverse of view and projection together (as they were)
    /// they were off by up to pixels, by a different amount for each position: the sky shook.
    #[test]
    fn view_rays_stay_exact_far_from_the_origin() {
        use glam::{DVec3, DVec4, Vec4};
        let (w, h) = (2692.0f64, 1435.0f64);
        let fov = 60f64.to_radians();
        let pixel = fov / h;
        let (near, far) = (0.03, 10000.0);
        let mut worst_new: f64 = 0.0;
        let mut worst_old: f64 = 0.0;
        let mut worst_point: f64 = 0.0;
        for k in 0..60 {
            let eye = DVec3::new(469.62 + 0.013 * k as f64, -31.7 + 0.004 * k as f64, 216.24);
            let target = eye + DVec3::new(-0.8, 0.05, -0.6);
            let view64 = glam::dcamera::rh::view::look_at_mat4(eye, target, DVec3::Y);
            let proj64 = glam::dcamera::rh::proj::directx::perspective(fov, w / h, near, far);
            // What the renderer has: single precision.
            let view = view64.as_mat4();
            let proj = proj64.as_mat4();
            let inv_view_proj = (proj * view).inverse();
            let (inv_view, inv_proj) = (view.inverse(), proj.inverse());
            let eye32 = eye.as_vec3();
            for ndc in [[0.3f32, 0.5], [-0.7, 0.2], [0.0, 0.9], [0.95, -0.4]] {
                let exact = {
                    let p = (proj64 * view64).inverse()
                        * DVec4::new(f64::from(ndc[0]), f64::from(ndc[1]), 1.0, 1.0);
                    (p.truncate() / p.w - eye).normalize()
                };
                let old = {
                    let p = inv_view_proj * Vec4::new(ndc[0], ndc[1], 1.0, 1.0);
                    (p.truncate() / p.w - eye32).normalize()
                };
                // `view_ray` in view.wgsl.
                let new = {
                    let v = inv_proj * Vec4::new(ndc[0], ndc[1], 1.0, 1.0);
                    (inv_view * (v.truncate() / v.w).extend(0.0))
                        .truncate()
                        .normalize()
                };
                // The angle between them, in pixels (from the cross product: an arc cosine of
                // a single-precision dot product is off by a third of a pixel on its own).
                let off = |d: Vec3| {
                    let d = d.as_dvec3().normalize();
                    d.cross(exact).length().atan2(d.dot(exact)) / pixel
                };
                worst_new = worst_new.max(off(new));
                worst_old = worst_old.max(off(old));
                // `world_from_depth`: a point 300 m away, where the camera's depth says.
                let at = eye + exact * 300.0;
                let clip = proj64 * view64 * at.extend(1.0);
                let depth = (clip.z / clip.w) as f32;
                let v = inv_proj * Vec4::new(ndc[0], ndc[1], depth, 1.0);
                let p = (inv_view * (v.truncate() / v.w).extend(1.0)).truncate();
                worst_point = worst_point.max((p.as_dvec3() - at).length());
            }
        }
        assert!(
            worst_new < 0.05,
            "the sky within 1/20 pixel: {worst_new:.3}"
        );
        assert!(
            worst_old > 4.0 * worst_new,
            "as it was: {worst_old:.3} px off"
        );
        // Depth itself (24-32 bits) is coarser out there than this: a few centimetres.
        assert!(
            worst_point < 0.25,
            "points within 25 cm at 300 m: {worst_point:.3}"
        );
    }

    /// A camera laid over another (clearing depth only: a cockpit, a weapon) with motion blur
    /// or depth of field shows the one under it where it draws nothing: the lens pass keeps
    /// its alpha (it wrote 1, blacking the camera under it out).
    #[test]
    fn an_overlay_with_a_lens_keeps_the_camera_under_it() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (view, items) = red_cube_view();
        let mut over = view.clone();
        over.clear = Clear::DepthOnly;
        over.post.motion_blur = 1.0;
        over.post.dof_radius = 8.0;
        over.post.dof_focus_distance = 1.0;
        over.post.dof_focus_range = 0.0;
        let full = [0.0, 0.0, 64.0, 64.0];
        // With the lens, then upscaled by DittoSR (which wrote 1 too, sharpened or not).
        let mut ditto = over.clone();
        ditto.post.motion_blur = 0.0;
        ditto.post.dof_radius = 0.0;
        ditto.quality.upscaler = Upscaler::DittoSr;
        ditto.quality.render_scale = 0.5;
        let mut sharp = ditto.clone();
        sharp.quality.sharpness = 1.0;
        for (name, over) in [("lens", &over), ("DittoSR", &ditto), ("sharpened", &sharp)] {
            for _ in 0..3 {
                renderer.render_camera(&mut target, 0, &view, &items, full);
                renderer.render_camera(&mut target, 1, over, &[], full);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("readback works");
            };
            let center = [
                img.rgba[(32 * 64 + 32) * 4],
                img.rgba[(32 * 64 + 32) * 4 + 1],
            ];
            assert!(
                center[0] > 150 && center[1] < center[0] / 2,
                "{name}: the cube under it shows: {center:?}"
            );
        }
    }

    /// A view holds the images of the effects it draws, made the first time they're on: not
    /// reflections', AO's or TAA's without them (about 100 MB of a 1080p view).
    #[test]
    fn views_make_their_effects_images_when_they_use_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [32, 32]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        renderer.render(&mut target, &view, &items);
        let made = |t: &Target| {
            let Some(Some(vt)) = t.views.first() else {
                unreachable!("drawn")
            };
            (
                vt.reflect.is_some(),
                vt.ssr.is_some(),
                vt.ao.is_some(),
                vt.history.is_some(),
            )
        };
        assert_eq!(made(&target), (false, false, false, false));
        view.quality.ssr = true;
        view.post.ssr_intensity = 1.0;
        view.quality.ambient_occlusion = AmbientOcclusion::Gtao;
        view.post.ao_intensity = 1.0;
        view.quality.anti_aliasing = AntiAliasing::Taa;
        renderer.render(&mut target, &view, &items);
        assert_eq!(made(&target), (true, true, true, true));
    }

    /// Two views of other skies drawn each frame (a preview beside the scene) keep both
    /// skies as captured: neither is captured and filtered again each frame; a sky that
    /// changes is, and still lights what's drawn.
    #[test]
    fn views_of_two_skies_keep_both() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [32, 32]);
        let (mut red, mut items) = red_cube_view();
        // A white cube lit by the sky alone.
        red.lights.clear();
        red.environment.ambient = AmbientMode::Sky;
        red.environment.sky = SkyMode::Color;
        red.environment.sky_color = Vec3::new(1.0, 0.0, 0.0);
        items[0].material = Arc::new(Material {
            key: "white".into(),
            base_color: [1.0; 4],
            ..Default::default()
        });
        let mut blue = red.clone();
        blue.environment.sky_color = Vec3::new(0.0, 0.0, 1.0);
        renderer.render(&mut target, &red, &items);
        renderer.render(&mut target, &blue, &items);
        let captured = renderer.environment.captures;
        assert_eq!(captured, 2);
        for _ in 0..3 {
            renderer.render(&mut target, &red, &items);
            renderer.render(&mut target, &blue, &items);
        }
        assert_eq!(renderer.environment.captures, captured, "kept");
        let mut green = red.clone();
        green.environment.sky_color = Vec3::new(0.0, 1.0, 0.0);
        renderer.render(&mut target, &green, &items);
        assert_eq!(renderer.environment.captures, captured + 1);
        // The blue sky, kept aside, still lights the view (not the green one now captured).
        renderer.render(&mut target, &blue, &items);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let i = (16 * 32 + 16) * 4;
        let cube = &img.rgba[i..i + 3];
        assert!(
            cube[2] > 20 && u32::from(cube[2]) > 2 * u32::from(cube[1]),
            "blue: {cube:?}"
        );
    }

    #[test]
    fn a_cube_in_front_of_the_camera_is_drawn_and_picked() {
        // Machines without a GPU skip this.
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (view, items) = red_cube_view();
        renderer.render(&mut target, &view, &items);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("readback works");
        };
        let px = |x: usize, y: usize| {
            let i = (y * 64 + x) * 4;
            [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
        };
        let center = px(32, 32);
        assert!(
            center[0] > 150 && center[1] < center[0] / 2,
            "the cube is red: {center:?}"
        );
        assert!(
            px(1, 1).iter().all(|&c| c < 8),
            "the background is black: {:?}",
            px(1, 1)
        );
        assert_eq!(renderer.pick(&view, &items, [64, 64], [32, 32]), Some(7));
        assert_eq!(renderer.pick(&view, &items, [64, 64], [1, 1]), None);
    }

    /// BC7 and BC6H textures go to the GPU as they are when it reads them, decoded when it
    /// doesn't (wgpu panics on a wrong size or format).
    #[test]
    fn bc7_and_bc6h_textures_upload() {
        let _gpu = gpu_lock();
        use umbara_assets::{TextureCompression, TextureKind};
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let bc = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
        let ldr = umbara_assets::ImageData {
            width: 32,
            height: 16,
            rgba: (0..32 * 16 * 4).map(|i| (i * 7 % 256) as u8).collect(),
            bc: None,
            hdr: Vec::new(),
        };
        let hdr = umbara_assets::ImageData::from_hdr(32, 16, &vec![3.0; 32 * 16 * 4]);
        let images: Vec<umbara_assets::ImageData> = [&ldr, &hdr]
            .into_iter()
            .map(|img| umbara_assets::ImageData {
                bc: img
                    .to_bc_with(TextureKind::Color, TextureCompression::High)
                    .map(Arc::new),
                rgba: Vec::new(),
                hdr: Vec::new(),
                ..img.clone()
            })
            .collect();
        for features in [wgpu::Features::empty(), bc] {
            let Ok((device, queue)) =
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    required_features: features,
                    ..Default::default()
                }))
            else {
                return;
            };
            for img in &images {
                assert!(img.bc.is_some());
                let _ = cache::upload(&device, &queue, img, &Default::default(), 0);
            }
        }
    }

    /// A mesh changed in place (a skinned mesh posed again: same allocation, a new revision)
    /// is drawn as it is now: its vertices are written over on the GPU.
    #[test]
    fn meshes_changed_in_place_are_drawn_anew() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (view, mut items) = red_cube_view();
        let mut mesh = Arc::new((*items[0].mesh).clone());
        items[0].mesh = mesh.clone();
        items[0].mesh_key = "moving".into();
        let centre = |renderer: &mut Renderer, target: &Target| {
            let img = renderer.read_pixels(target);
            img.map(|img| img.rgba[(32 * 64 + 32) * 4])
        };
        renderer.render(&mut target, &view, &items);
        assert!(
            centre(&mut renderer, &target).is_some_and(|r| r > 150),
            "drawn"
        );
        drop(items);
        // Moved far to the side, in place.
        let m = Arc::make_mut(&mut mesh);
        for p in &mut m.positions {
            p[0] += 10.0;
        }
        m.revision += 1;
        let (_, mut items) = red_cube_view();
        let before = Arc::as_ptr(&mesh);
        items[0].mesh = mesh.clone();
        items[0].mesh_key = "moving".into();
        assert_eq!(Arc::as_ptr(&items[0].mesh), before);
        renderer.render(&mut target, &view, &items);
        assert!(
            centre(&mut renderer, &target).is_some_and(|r| r < 8),
            "moved away"
        );
    }

    /// Standard multiplies the vertex colours into its base colour: a white cube painted green
    /// is green; with the material's Vertex Colors off, white. Its glow takes them only when
    /// the material asks (`vertex_emission`, a line's or trail's own material).
    #[test]
    fn vertex_colours_tint_standard() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (view, mut items) = red_cube_view();
        let n = items[0].mesh.positions.len();
        let green = (*items[0].mesh).clone();
        let green = Arc::new(green.with_colors(Some(vec![[0.0, 1.0, 0.0, 1.0]; n])));
        items[0].mesh = green;
        items[0].mesh_key = "green-cube".into();
        items[0].material = Arc::new(Material {
            key: "white".into(),
            base_color: [1.0; 4],
            smoothness: 0.2,
            ..Default::default()
        });
        renderer.render(&mut target, &view, &items);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("readback works");
        };
        let i = (32 * 64 + 32) * 4;
        let c = [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]];
        assert!(c[1] > 150 && c[0] < c[1] / 3 && c[2] < c[1] / 3, "{c:?}");
        items[0].material = Arc::new(Material {
            key: "white, no vertex colours".into(),
            base_color: [1.0; 4],
            smoothness: 0.2,
            vertex_colors: false,
            ..Default::default()
        });
        renderer.render(&mut target, &view, &items);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("readback works");
        };
        let c = [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]];
        assert!(
            c[0] > 150 && c[0].abs_diff(c[1]) < 12 && c[0].abs_diff(c[2]) < 12,
            "white, the green left out: {c:?}"
        );
        // A black, glowing white material: its glow is white, unless the vertex colours tint
        // it too (a ribbon's own material), then green.
        let glowing = |key: &str, vertex_emission: bool| {
            Arc::new(Material {
                key: key.into(),
                base_color: [0.0, 0.0, 0.0, 1.0],
                emission: [1.0; 3],
                vertex_emission,
                ..Default::default()
            })
        };
        let mut glow = |material| {
            items[0].material = material;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("readback works");
            };
            [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
        };
        let c = glow(glowing("white glow", false));
        assert!(
            c[0] > 150 && c[0].abs_diff(c[1]) < 12 && c[0].abs_diff(c[2]) < 12,
            "its own glow, white: {c:?}"
        );
        let c = glow(glowing("white glow, tinted", true));
        assert!(
            c[1] > 150 && c[0] < c[1] / 2 && c[2] < c[1] / 2,
            "its glow in the vertex colour (the sky's reflection over it): {c:?}"
        );
    }

    /// Every quality option, light kind and shadow filter renders (wgpu panics on a
    /// validation error) and still shows the red cube.
    /// Point upscaling: a quarter-size frame drawn as 4 × 4 blocks of one colour each, the
    /// cube's edges as hard as the blocks; smooth upscaling blends across them.
    #[test]
    fn point_upscaling_draws_square_pixels() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        // Pixels inside a block that differ from its first, and colours seen.
        let mut look = |upscaler| {
            let (mut view, items) = red_cube_view();
            view.quality.render_scale = 0.25;
            view.quality.upscaler = upscaler;
            view.quality.anti_aliasing = AntiAliasing::None;
            let mut target = Target::new(&device, [64, 64]);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("readback works");
            };
            let at = |x: usize, y: usize| {
                let i = (y * 64 + x) * 4;
                [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
            };
            let mut off = 0;
            let mut colours = std::collections::HashSet::new();
            for y in 0..64 {
                for x in 0..64 {
                    colours.insert(at(x, y));
                    if at(x, y) != at(x / 4 * 4, y / 4 * 4) {
                        off += 1;
                    }
                }
            }
            (off, colours.len())
        };
        let (off, colours) = look(Upscaler::Point);
        assert_eq!(off, 0, "every block one colour");
        assert!(colours > 1, "the cube is there");
        let (off, _) = look(Upscaler::Bilinear);
        assert!(off > 0, "smooth upscaling blends within blocks");
    }

    /// TAA's settings: a cube sliding over a striped wall without motion vectors leaves less
    /// of itself behind (red left of where it is now) with a short history and a tight clip
    /// than with a long, loose one.
    #[test]
    fn taa_history_and_clip_set_how_much_trails() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let (template, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        // A wall of grey and white stripes behind it.
        let mut wall = Vec::new();
        for i in 0..16 {
            let mut stripe = items[0].clone();
            stripe.mesh_key = "builtin:plane".into();
            stripe.mesh = plane.clone();
            stripe.id = 10 + i;
            stripe.material = Arc::new(Material {
                key: format!("stripe{}", i % 2),
                base_color: if i % 2 == 0 { [0.2; 4] } else { [0.9; 4] },
                ..Default::default()
            });
            let x = -4.0 + i as f32 * 0.5 + 0.25;
            stripe.model = Mat4::from_translation(Vec3::new(x, 0.0, -1.0))
                * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                * Mat4::from_scale(Vec3::new(0.05, 1.0, 0.8));
            stripe.prev_model = stripe.model;
            wall.push(stripe);
        }
        let trail = |history: f32, clip: f32| {
            let mut renderer = Renderer::new(&device, &queue);
            let mut target = Target::new(&device, [96, 96]);
            let mut cube = items[0].clone();
            cube.model = Mat4::from_scale(Vec3::splat(0.5));
            let at = |i: i32| {
                Mat4::from_translation(Vec3::new(-1.0 + i as f32 * 0.08, 0.0, 0.0))
                    * Mat4::from_scale(Vec3::splat(0.5))
            };
            let frame = |renderer: &mut Renderer, target: &mut Target, view: &View, i: i32| {
                let mut c = cube.clone();
                c.model = at(i);
                // Its motion unknown (as for what moves without motion vectors): the
                // history is all that keeps the trail back.
                c.prev_model = c.model;
                let mut all = wall.clone();
                all.push(c);
                renderer.render(target, view, &all);
                renderer.read_pixels(target)
            };
            let mut view = template.clone();
            view.quality.anti_aliasing = AntiAliasing::Taa;
            view.quality.taa_history = history;
            view.quality.taa_clip = clip;
            let mut img = None;
            for i in 0..20 {
                img = frame(&mut renderer, &mut target, &view, i);
            }
            // Where the cube is now, drawn alone and sharp.
            let mut plain = view.clone();
            plain.quality.anti_aliasing = AntiAliasing::None;
            let mut r2 = Renderer::new(&device, &queue);
            let mut t2 = Target::new(&device, [96, 96]);
            let (Some(img), Some(now)) = (img, frame(&mut r2, &mut t2, &plain, 19)) else {
                unreachable!()
            };
            // Behind it: left of its left edge now (a jittered edge's pixel spared).
            let reddish = |px: &[u8]| i64::from(px[0]) - i64::from(px[1]);
            let at = |img: &[u8], x: usize, y: usize| reddish(&img[(y * 96 + x) * 4..][..4]);
            let left = (0..96usize)
                .find(|&x| (0..96).any(|y| at(&now.rgba, x, y) > 40))
                .unwrap_or(0);
            (0..96usize)
                .flat_map(|y| (0..left.saturating_sub(2)).map(move |x| (x, y)))
                .map(|(x, y)| at(&img.rgba, x, y).max(0))
                .sum::<i64>()
        };
        let long = trail(0.97, 2.0);
        let short = trail(0.5, 0.5);
        eprintln!("taa trails: long {long}, short {short}");
        assert!(short < long, "{short} vs {long}");
    }

    /// The background moves as the camera turns: its motion is written where nothing is
    /// drawn (temporal passes took it for still, and what stood against the sky trailed over
    /// it), about as the still cube in front moves.
    #[test]
    fn the_background_moves_as_the_camera_turns() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::Taa;
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        for yaw in [0.0f32, 0.05] {
            view.view =
                Mat4::from_rotation_y(yaw) * Mat4::from_translation(Vec3::new(0.0, 0.0, -3.0));
            renderer.render(&mut target, &view, &items);
        }
        let Some((motion, _)) = renderer.read_motion(&target) else {
            unreachable!()
        };
        let at = |x: usize, y: usize| motion[y * 64 + x];
        let (cube, corner) = (at(32, 32), at(2, 2));
        assert!(cube[0].abs() > 0.005, "the camera turned: {cube:?}");
        assert!(
            corner[0].signum() == cube[0].signum() && corner[0].abs() > cube[0].abs() * 0.5,
            "the background moved as the cube did: {corner:?} vs {cube:?}"
        );
    }

    /// The post passes' textures are made when their passes are on, and let go a while
    /// after they're turned off.
    #[test]
    fn post_textures_are_made_on_use() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [32, 32]);
        let (mut view, items) = red_cube_view();
        let mut draw = |view: &View, times: u32| {
            for _ in 0..times {
                renderer.render(&mut target, view, &items);
            }
            target.views[0].as_ref().map(|v| v.post.made())
        };
        view.quality.bloom = false;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.sharpening = 0.0;
        view.post.local_exposure = 0.0;
        assert_eq!(draw(&view, 1), Some([false; 5]), "none on");
        view.quality.bloom = true;
        view.post.bloom_intensity = 1.0;
        view.quality.anti_aliasing = AntiAliasing::Smaa;
        view.post.sharpening = 0.5;
        view.post.local_exposure = 0.5;
        assert_eq!(draw(&view, 1), Some([true; 5]), "all on");
        view.quality.bloom = false;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.sharpening = 0.0;
        view.post.local_exposure = 0.0;
        assert_eq!(draw(&view, 2), Some([true; 5]), "kept a while");
        assert_eq!(draw(&view, 130), Some([false; 5]), "let go");
    }

    /// A camera cut shows no motion from the frame before (it'd blur the whole image, and
    /// temporal passes would bring that frame's image in).
    #[test]
    fn camera_cuts_show_no_motion() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::Taa;
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        for yaw in [0.0f32, 0.3] {
            view.view =
                Mat4::from_rotation_y(yaw) * Mat4::from_translation(Vec3::new(0.0, 0.0, -3.0));
            view.cut = yaw > 0.0;
            renderer.render(&mut target, &view, &items);
        }
        let Some((motion, _)) = renderer.read_motion(&target) else {
            unreachable!()
        };
        for at in [motion[32 * 64 + 32], motion[2 * 64 + 2]] {
            assert!(at[0].abs() < 1e-4 && at[1].abs() < 1e-4, "{at:?}");
        }
    }

    /// Where the cube's red is in an image: its pixels' count and their mean x.
    fn red_pixels(img: &ImageData) -> (u32, f32) {
        let (mut n, mut sx) = (0u32, 0.0f32);
        for (i, p) in img.rgba.as_chunks::<4>().0.iter().enumerate() {
            if p[0] > 60 && p[1] < 40 {
                n += 1;
                sx += (i as u32 % img.width) as f32;
            }
        }
        (n, sx / n.max(1) as f32)
    }

    /// Frame generation: the image made between two frames of a turning camera has the cube
    /// where a frame drawn at that moment has it, whole (not two faded cubes, as a blend of the
    /// frames would be); none is made for the first frame, and a still view makes the frame
    /// again.
    #[test]
    fn generated_frames_show_what_is_between_the_frames_around_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let (mut view, items) = red_cube_view();
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let mut truth = Target::new(&device, [128, 128]);
        let look = |yaw: f32| {
            Mat4::from_rotation_y(yaw) * Mat4::from_translation(Vec3::new(0.0, 0.0, -3.0))
        };
        view.view = look(0.0);
        renderer.render(&mut target, &view, &items);
        assert_eq!(
            renderer.generate_frames_at(&mut target, &[0.5]),
            0,
            "nothing before the first frame"
        );
        let Some(a) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        view.view = look(0.12);
        renderer.render(&mut truth, &view, &items);
        let Some(mid) = renderer.read_pixels(&truth) else {
            unreachable!()
        };
        view.view = look(0.24);
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.generate_frames_at(&mut target, &[0.5]), 1);
        let Some(made) = renderer.read_generated(&target, 0) else {
            unreachable!()
        };
        let (na, xa) = red_pixels(&a);
        let (nm, xm) = red_pixels(&mid);
        let (ng, xg) = red_pixels(&made);
        assert!((xa - xm).abs() > 8.0, "the cube moved: {xa} -> {xm}");
        assert!((xg - xm).abs() < 1.5, "the cube halfway: {xg} against {xm}");
        assert!(
            (ng as f32 - nm as f32).abs() < nm as f32 * 0.08,
            "the cube whole: {ng} red pixels against {nm} ({na} in the first frame)"
        );
        // A still view: the frame again.
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.generate_frames_at(&mut target, &[0.5]), 1);
        let (Some(still), Some(made)) = (
            renderer.read_pixels(&target),
            renderer.read_generated(&target, 0),
        ) else {
            unreachable!()
        };
        let off = still
            .rgba
            .iter()
            .zip(&made.rgba)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(off <= 2, "a still view's frame made again: off by {off}");
        // 4x: three made, the cube a quarter, half and three quarters of the way; none after a
        // frame drawn without being kept (it'd be from one older).
        view.view = look(0.0);
        renderer.render(&mut target, &view, &items);
        target.forget_generated();
        view.view = look(0.24);
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.generate_frames(&mut target, 4), 0, "forgotten");
        view.view = look(0.48);
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.generate_frames(&mut target, 4), 3);
        assert_eq!(target.generated(), 3);
        assert!(renderer.read_generated(&target, 3).is_none(), "three made");
        let mut xs = Vec::new();
        for (i, yaw) in [0.30f32, 0.36, 0.42].into_iter().enumerate() {
            view.view = look(yaw);
            renderer.render(&mut truth, &view, &items);
            let (Some(mid), Some(made)) = (
                renderer.read_pixels(&truth),
                renderer.read_generated(&target, i),
            ) else {
                unreachable!()
            };
            let (xm, xg) = (red_pixels(&mid).1, red_pixels(&made).1);
            assert!((xg - xm).abs() < 1.5, "image {i}: {xg} against {xm}");
            xs.push(xg);
        }
        assert!(
            (xs[0] - xs[1]).abs() > 2.0 && (xs[1] - xs[2]).abs() > 2.0,
            "each at its own moment: {xs:?}"
        );
    }

    /// Local exposure: a dimly lit cube comes up towards mid grey and a glaring one down, more
    /// with more strength, never past the limit; off, nothing changes.
    #[test]
    fn local_exposure_brings_areas_towards_mid_grey() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (template, items) = red_cube_view();
        // The cube's red (summed) lit by `light`, at this strength and limit.
        let mut red = |light: f32, strength: f32, limit: f32| {
            let mut view = template.clone();
            view.lights[0].color = Vec3::splat(light);
            view.post.tonemapper = Tonemapper::Neutral;
            view.post.local_exposure = strength;
            view.post.local_exposure_limit = limit;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba.chunks(4).map(|p| i64::from(p[0])).sum::<i64>()
        };
        let dim = red(0.05, 0.0, 2.0);
        let (lifted, more) = (red(0.05, 0.5, 2.0), red(0.05, 1.0, 2.0));
        assert!(
            dim < lifted && lifted < more,
            "lifted: {dim} -> {lifted} -> {more}"
        );
        // A stop at most: under twice as bright.
        let held = red(0.05, 1.0, 0.5);
        assert!(
            held < more && held < dim * 2,
            "the limit: {dim} -> {held} ({more})"
        );
        assert_eq!(red(0.05, 0.0, 4.0), dim, "off: as it was");
        // A white cube lit brightly: brought down.
        let mut white = items.clone();
        white[0].material = Arc::new(Material {
            key: "white".into(),
            base_color: [1.0; 4],
            ..Default::default()
        });
        let mut glare = |strength: f32| {
            let mut view = template.clone();
            view.lights[0].color = Vec3::splat(1.5);
            view.post.tonemapper = Tonemapper::Neutral;
            view.post.local_exposure = strength;
            renderer.render(&mut target, &view, &white);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba.chunks(4).map(|p| i64::from(p[1])).sum::<i64>()
        };
        let (bright, tamed) = (glare(0.0), glare(1.0));
        assert!(tamed < bright, "the glare tamed: {bright} -> {tamed}");
    }

    #[test]
    fn every_feature_renders() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let shadow = |filter| {
            Some(LightShadow {
                contact: 0.0,
                filter,
                strength: 1.0,
                bias: 0.05,
                normal_bias: 0.4,
                size: 0.1,
            })
        };
        type Variant = Box<dyn Fn(&mut View)>;
        let variants: Vec<Variant> = vec![
            Box::new(|v| {
                v.quality.anti_aliasing = AntiAliasing::Taa;
                v.quality.ambient_occlusion = AmbientOcclusion::Gtao;
                v.quality.ssr = true;
                v.quality.bloom = true;
                v.clear = Clear::Sky;
            }),
            Box::new(|v| {
                v.quality.upscaler = Upscaler::DittoSr;
                v.quality.render_scale = 0.5;
                v.quality.ambient_occlusion = AmbientOcclusion::Cortao;
            }),
            Box::new(|v| {
                v.quality.upscaler = Upscaler::DittoSr;
                v.quality.render_scale = 0.33;
                v.quality.sharpness = 1.0;
            }),
            Box::new(|v| {
                v.quality.anti_aliasing = AntiAliasing::Fxaa;
                v.quality.render_scale = 0.5;
            }),
            Box::new(|v| {
                v.quality.upscaler = Upscaler::Point;
                v.quality.render_scale = 0.25;
            }),
            Box::new(|v| {
                v.quality.upscaler = Upscaler::DittoSr;
                v.quality.render_scale = 0.5;
                v.post.dof_radius = 4.0;
                v.post.dof_near_radius = 4.0;
                v.post.dof_focus_distance = 3.0;
                v.post.motion_blur = 0.5;
            }),
        ];
        for (n, variant) in variants.iter().enumerate() {
            let (mut view, items) = red_cube_view();
            view.lights[0].shadow = shadow(ShadowFilter::Hard);
            view.lights.push(Light {
                kind: LightKind::Point,
                position: Vec3::new(1.5, 1.0, 1.5),
                direction: Vec3::NEG_Z,
                color: Vec3::new(2.0, 0.0, 0.0),
                range: 6.0,
                inner_cos: 1.0,
                outer_cos: 1.0,
                right: Vec3::X,
                size: glam::Vec2::ZERO,
                shadow: shadow(ShadowFilter::Soft),
                layers: u8::MAX,
                cookie: None,
            });
            view.lights.push(Light {
                kind: LightKind::Spot,
                position: Vec3::new(-1.5, 1.0, 2.0),
                direction: Vec3::new(0.5, -0.3, -1.0).normalize(),
                color: Vec3::new(2.0, 0.0, 0.0),
                range: 8.0,
                inner_cos: 0.9,
                outer_cos: 0.8,
                right: Vec3::X,
                size: glam::Vec2::ZERO,
                shadow: shadow(ShadowFilter::Pcss),
                layers: u8::MAX,
                cookie: None,
            });
            variant(&mut view);
            let mut target = Target::new(&device, [96, 96]);
            for _ in 0..4 {
                renderer.render(&mut target, &view, &items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("readback works");
            };
            let i = (48 * 96 + 48) * 4;
            let c = [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]];
            assert!(
                c[0] > 100 && c[1] < c[0] / 2,
                "variant {n}: the cube is red: {c:?}"
            );
        }
    }

    /// A floor reaching behind a spot light (past its near plane) doesn't shadow itself: what
    /// it casts is where it is, not pulled up to the light.
    #[test]
    fn floors_past_a_spot_lights_near_plane_cast_where_they_are() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut look = |casts: bool| {
            let (mut view, mut items) = red_cube_view();
            view.environment.ambient_color = Vec3::ZERO;
            view.environment.sky = SkyMode::Color;
            view.environment.sky_color = Vec3::ZERO;
            view.environment.ambient_intensity = 0.0;
            view.lights[0] = Light {
                kind: LightKind::Spot,
                position: Vec3::new(0.0, -0.2, 0.5),
                direction: Vec3::new(0.0, -1.0, -1.2).normalize(),
                color: Vec3::splat(4.0),
                range: 12.0,
                inner_cos: 0.6,
                outer_cos: 0.4,
                right: Vec3::X,
                size: glam::Vec2::ZERO,
                shadow: Some(LightShadow {
                    contact: 0.0,
                    filter: ShadowFilter::Hard,
                    strength: 1.0,
                    bias: 0.02,
                    normal_bias: 0.2,
                    size: 0.1,
                }),
                layers: u8::MAX,
                cookie: None,
            };
            items[0].mesh = plane.clone();
            items[0].mesh_key = "builtin:plane".into();
            items[0].model = Mat4::from_translation(Vec3::new(0.0, -0.5, 0.0))
                * Mat4::from_scale(Vec3::splat(20.0));
            items[0].cast_shadows = casts;
            let mut target = Target::new(&device, [64, 64]);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            // The floor's lower half: what the light shows of it.
            (36..64)
                .flat_map(|y| (0..64).map(move |x| (y * 64 + x) * 4))
                .map(|i| u32::from(img.rgba[i]))
                .sum::<u32>()
        };
        let (open, casting) = (look(false), look(true));
        assert!(open > 64 * 28 * 10, "lit: {open}");
        assert!(casting * 10 > open * 9, "{casting} of {open}");
    }

    /// A cube drawn with a project shader: unlit, its colour is the property's; lit and cut
    /// out, every pass (prepass, shadows, picking) takes it.
    #[test]
    fn project_shaders_draw_their_surface() {
        use umbara_assets::ShaderDecl;
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let shader = |lighting: &str| {
            ShaderDecl::parse(&format!(
                r#"shader "Test" {{ lighting: {lighting} }}
properties {{ color: Color = (0, 1, 0, 1), hole: Range(0, 1) = 0.2, }}
fn surface(in: SurfaceInput) -> Surface {{
    var s = default_surface();
    s.albedo = props.color.rgb;
    s.alpha = select(1.0, 0.0, in.uv.x < props.hole);
    return s;
}}"#
            ))
        };
        for (lighting, surface) in [("unlit", Surface::Opaque), ("lit", Surface::Cutout)] {
            let Ok(decl) = shader(lighting) else {
                unreachable!("the shader reads");
            };
            assert_eq!(custom::check(&decl), Ok(()));
            let props = decl.pack(&Default::default());
            let (mut view, mut items) = red_cube_view();
            view.lights[0].shadow = Some(LightShadow {
                contact: 0.0,
                filter: ShadowFilter::Soft,
                strength: 1.0,
                bias: 0.05,
                normal_bias: 0.4,
                size: 0.1,
            });
            view.environment.ambient_color = Vec3::splat(0.3);
            items[0].material = Arc::new(Material {
                key: format!("custom {lighting}"),
                shading: if lighting == "unlit" {
                    Shading::Unlit
                } else {
                    Shading::Standard
                },
                surface,
                custom: Some(custom::CustomMaterial::new(
                    Arc::new(decl),
                    props,
                    Vec::new(),
                    Vec::new(),
                )),
                ..Default::default()
            });
            let mut target = Target::new(&device, [64, 64]);
            for _ in 0..2 {
                renderer.render(&mut target, &view, &items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("readback works");
            };
            let i = (32 * 64 + 32) * 4;
            let c = [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]];
            assert!(
                // Green, lit (a highlight adds some white).
                c[1] > 100 && c[1] > c[0] + 60 && c[1] > c[2] + 60,
                "{lighting}: the cube is the shader's green: {c:?}"
            );
            assert_eq!(renderer.pick(&view, &items, [64, 64], [32, 32]), Some(7));
        }
    }

    /// A custom material from WGSL, for the tests below.
    fn custom_material(key: &str, source: &str, surface: Surface) -> Arc<Material> {
        use umbara_assets::ShaderDecl;
        let decl = ShaderDecl::parse(source);
        let Ok(decl) = decl else {
            unreachable!("{key}: {:?}", decl.err());
        };
        assert_eq!(custom::check(&decl), Ok(()), "{key}");
        let props = decl.pack(&Default::default());
        let unlit = custom::unlit(&decl);
        let textures = vec![None; decl.textures().count()];
        Arc::new(Material {
            key: key.into(),
            shading: if unlit {
                Shading::Unlit
            } else {
                Shading::Standard
            },
            surface,
            custom: Some(custom::CustomMaterial::new(
                Arc::new(decl),
                props,
                textures,
                Vec::new(),
            )),
            ..Default::default()
        })
    }

    fn center(renderer: &mut Renderer, target: &Target) -> [u8; 3] {
        let Some(img) = renderer.read_pixels(target) else {
            unreachable!("readback works");
        };
        let i = (32 * 64 + 32) * 4;
        [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
    }

    /// A shader's `light()` and `ambient()` light it in place of Standard: each light's share
    /// and the surroundings', as they say.
    #[test]
    fn shaders_light_themselves() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let cases = [
            // Each light: blue, whatever the albedo (red).
            (
                "light",
                r#"shader "L" { lighting: lit }
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    s.albedo = vec3<f32>(1.0, 0.0, 0.0);
    return s;
}
fn light(in: LightInput) -> vec3<f32> {
    return vec3<f32>(0.0, 0.0, 0.5) * saturate(dot(in.normal, in.direction)) * in.shadow;
}
fn ambient(in: AmbientInput) -> vec3<f32> {
    return vec3<f32>(0.0);
}"#,
                [false, false, true],
            ),
            // The surroundings only: green.
            (
                "ambient",
                r#"shader "A" { lighting: lit }
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    s.albedo = vec3<f32>(1.0, 0.0, 0.0);
    return s;
}
fn light(in: LightInput) -> vec3<f32> {
    return vec3<f32>(0.0);
}
fn ambient(in: AmbientInput) -> vec3<f32> {
    return vec3<f32>(0.0, 0.6, 0.0);
}"#,
                [false, true, false],
            ),
            // Standard's lighting called from `light()`: red, as Standard draws it (its
            // highlight adds a little white).
            (
                "standard",
                r#"shader "S" { lighting: lit }
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    s.albedo = vec3<f32>(1.0, 0.0, 0.0);
    return s;
}
fn light(in: LightInput) -> vec3<f32> {
    return standard_light(in);
}"#,
                [true, false, false],
            ),
        ];
        for (key, source, expect) in cases {
            let (view, mut items) = red_cube_view();
            items[0].material = custom_material(key, source, Surface::Opaque);
            let mut target = Target::new(&device, [64, 64]);
            for _ in 0..2 {
                renderer.render(&mut target, &view, &items);
            }
            let c = center(&mut renderer, &target);
            for (ch, on) in expect.into_iter().enumerate() {
                let others = (0..3).filter(|&o| o != ch).map(|o| c[o]).max().unwrap_or(0);
                if on {
                    assert!(
                        c[ch] > 60 && c[ch] > others + 60,
                        "{key}: channel {ch}: {c:?}"
                    );
                }
            }
        }
    }

    /// A transparent surface reading the scene behind it sees the opaque scene's colour (here
    /// turned from red to blue) and how far it is (farther than itself), blended in order or
    /// with order-independent transparency.
    #[test]
    fn transparent_shaders_see_the_scene_behind() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let (mut view, mut items) = red_cube_view();
        let glass = r#"shader "Glass" { lighting: unlit, surface: transparent }
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    let behind = scene_color(in.screen_uv);
    let deeper = scene_depth(in.screen_uv) > in.depth + 0.1;
    s.albedo = vec3<f32>(behind.b, select(0.0, 1.0, deeper), behind.r);
    s.alpha = 1.0;
    return s;
}"#;
        let mut front = items[0].clone();
        front.material = custom_material("glass", glass, Surface::Transparent);
        // A thin slab between the camera and the cube.
        front.model = Mat4::from_translation(Vec3::new(0.0, 0.0, 1.5))
            * Mat4::from_scale(Vec3::new(2.0, 2.0, 0.05));
        front.id = 8;
        items.push(front);
        for oit in [false, true] {
            view.quality.oit = oit;
            let mut renderer = Renderer::new(&device, &queue);
            let mut target = Target::new(&device, [64, 64]);
            for _ in 0..2 {
                renderer.render(&mut target, &view, &items);
            }
            let c = center(&mut renderer, &target);
            assert!(
                c[2] > 100 && c[2] > c[0] + 100,
                "oit {oit}: the red behind, as blue: {c:?}"
            );
            assert!(c[1] > 200, "oit {oit}: what's behind is farther: {c:?}");
        }
    }

    /// Static properties pick a variant: the same shader draws differently by material.
    #[test]
    fn static_properties_make_variants() {
        use umbara_assets::{PropertyValue, ShaderDecl};
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let Ok(decl) = ShaderDecl::parse(
            r#"shader "Test/Variant" { lighting: unlit }
properties { green: static Toggle = false, }
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    s.albedo = vec3<f32>(1.0, 0.0, 0.0);
    if (green) {
        s.albedo = vec3<f32>(0.0, 1.0, 0.0);
    }
    return s;
}
"#,
        ) else {
            unreachable!("the shader reads");
        };
        let decl = Arc::new(decl);
        let mut colours = Vec::new();
        for on in [false, true] {
            let mut values = std::collections::BTreeMap::new();
            values.insert("green".to_owned(), PropertyValue::Bool(on));
            let (view, mut items) = red_cube_view();
            items[0].material = Arc::new(Material {
                key: format!("variant {on}"),
                shading: Shading::Unlit,
                custom: Some(custom::CustomMaterial::new(
                    decl.clone(),
                    decl.pack(&values),
                    Vec::new(),
                    decl.constants(&values),
                )),
                ..Default::default()
            });
            let mut target = Target::new(&device, [64, 64]);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("readback works");
            };
            let i = (32 * 64 + 32) * 4;
            colours.push([img.rgba[i], img.rgba[i + 1]]);
        }
        assert!(colours[0][0] > 150 && colours[0][1] < 60, "{colours:?}");
        assert!(colours[1][1] > 150 && colours[1][0] < 60, "{colours:?}");
    }

    /// A post-processing shader draws over the image, by its weight.
    #[test]
    fn post_effects_draw_over_the_image() {
        use umbara_assets::ShaderDecl;
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let Ok(decl) = ShaderDecl::parse(
            r#"shader "Test/Green" { stage: post }
properties { level: Float = 1, }
fn post(in: PostInput) -> vec4<f32> {
    // Green where something is near, the image elsewhere.
    if (in.depth < 50.0) {
        return vec4<f32>(0.0, props.level, 0.0, 1.0);
    }
    return in.color;
}
"#,
        ) else {
            unreachable!("the shader reads");
        };
        assert_eq!(custom::check(&decl), Ok(()));
        let decl = Arc::new(decl);
        let mut seen = Vec::new();
        for weight in [1.0, 0.0] {
            let (mut view, items) = red_cube_view();
            view.effects = vec![PostEffect {
                material: Arc::new(Material {
                    key: "green effect".into(),
                    custom: Some(custom::CustomMaterial::new(
                        decl.clone(),
                        decl.pack(&Default::default()),
                        Vec::new(),
                        Vec::new(),
                    )),
                    ..Default::default()
                }),
                weight,
            }];
            let mut target = Target::new(&device, [64, 64]);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("readback works");
            };
            let px = |x: usize, y: usize| {
                let i = (y * 64 + x) * 4;
                [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
            };
            seen.push((px(32, 32), px(1, 1)));
        }
        let ((cube, sky), (plain, _)) = (seen[0], seen[1]);
        assert!(
            cube[1] > 150 && cube[0] < 60,
            "the cube turned green: {cube:?}"
        );
        assert!(sky.iter().all(|&c| c < 8), "the background stayed: {sky:?}");
        assert!(
            plain[0] > 100 && plain[1] < 60,
            "at weight 0, the image as it was: {plain:?}"
        );
    }

    /// A white cube off to the side: chromatic aberration fringes its edges (red and blue
    /// apart), and leaves the centre of the image alone.
    #[test]
    fn chromatic_aberration_fringes_the_edges() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let (mut view, mut items) = red_cube_view();
        items[0].model = Mat4::from_translation(Vec3::new(1.0, 0.0, 0.0));
        items[0].material = Arc::new(Material {
            key: "white".into(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            ..Default::default()
        });
        let mut shade = |amount: f32| -> Vec<u8> {
            view.post.chromatic_aberration = amount;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let fringed = |img: &[u8]| img.chunks(4).filter(|p| p[0].abs_diff(p[2]) > 30).count();
        let plain = shade(0.0);
        let with = shade(1.0);
        assert_eq!(fringed(&plain), 0, "white is white");
        assert!(fringed(&with) > 20, "{} fringed pixels", fringed(&with));
        let centre = (64 * 128 + 64) * 4;
        assert_eq!(plain[centre..centre + 4], with[centre..centre + 4]);
    }

    /// On a wide screen the vignette follows its shape (its sides as dark as its top), or,
    /// rounded, is a circle (its sides darker).
    #[test]
    fn vignettes_follow_the_screen_or_are_round() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [256, 64]);
        let (mut view, items) = red_cube_view();
        view.post.vignette_intensity = 1.0;
        view.post.vignette_smoothness = 0.6;
        view.post.vignette_color = Vec3::new(0.0, 1.0, 0.0);
        let mut green = |rounded: bool| -> (u8, u8) {
            view.post.vignette_rounded = rounded;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let at = |x: usize, y: usize| img.rgba[(y * 256 + x) * 4 + 1];
            // The middle of the left edge, and of the top edge.
            (at(1, 32), at(128, 1))
        };
        let (side, top) = green(false);
        assert!(
            side.abs_diff(top) < 24,
            "the screen's shape: {side} vs {top}"
        );
        let (side, top) = green(true);
        assert!(side > top + 40, "round: {side} vs {top}");
    }

    /// A vertex function moves the mesh: here, out of the camera's view.
    #[test]
    fn vertex_functions_move_what_is_drawn() {
        use umbara_assets::ShaderDecl;
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let Ok(decl) = ShaderDecl::parse(
            r#"shader "Test/Away" { lighting: unlit, bounds: 100 }
properties { away: Float = 50, }
fn vertex(in: VertexInput) -> Vertex {
    var v = vertex_of(in);
    v.position.x = v.position.x + props.away;
    return v;
}
fn surface(in: SurfaceInput) -> Surface { return default_surface(); }
"#,
        ) else {
            unreachable!("the shader reads");
        };
        let props = decl.pack(&Default::default());
        let (view, mut items) = red_cube_view();
        items[0].material = Arc::new(Material {
            key: "away".into(),
            shading: Shading::Unlit,
            custom: Some(custom::CustomMaterial::new(
                Arc::new(decl),
                props,
                Vec::new(),
                Vec::new(),
            )),
            ..Default::default()
        });
        let mut target = Target::new(&device, [64, 64]);
        renderer.render(&mut target, &view, &items);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("readback works");
        };
        let i = (32 * 64 + 32) * 4;
        assert!(
            img.rgba[i..i + 3].iter().all(|&c| c < 8),
            "the cube moved away: {:?}",
            &img.rgba[i..i + 3]
        );
    }

    /// A white cube on a white floor, lit only by white ambient light, with CORTAO: what's
    /// left in the image is the ambient occlusion. Returns the image and its noise: how far,
    /// on average, a floor pixel is from the mean of its 3×3 neighbourhood.
    fn cortao_floor(quality: u32, denoise: bool) -> Option<(umbara_assets::ImageData, f32)> {
        ao_floor(AmbientOcclusion::Cortao, quality, denoise, false)
    }

    /// [`cortao_floor`] with either method, at full or half resolution.
    fn ao_floor(
        mode: AmbientOcclusion,
        quality: u32,
        denoise: bool,
        half: bool,
    ) -> Option<(umbara_assets::ImageData, f32)> {
        let (device, queue, _gpu) = device()?;
        let mut renderer = Renderer::new(&device, &queue);
        let eye = Vec3::new(2.2, 2.6, 3.2);
        let proj = glam::camera::rh::proj::directx::perspective(0.9, 1.0, 0.1, 100.0);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 0.2, 0.0), Vec3::Y);
        let mut view = View::new(look, proj, false, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.8);
        view.quality.bloom = false;
        view.quality.ssr = false;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = mode;
        view.quality.ambient_occlusion_quality = quality;
        view.post.ao_intensity = 1.5;
        view.post.ao_radius = 1.0;
        view.post.ao_denoise = denoise;
        view.post.ao_half = half;
        let white = Arc::new(Material {
            key: "white".into(),
            base_color: [1.0; 4],
            smoothness: 0.0,
            ..Default::default()
        });
        let item = |mesh: &str, model: Mat4| DrawItem {
            mesh_key: format!("builtin:{mesh}").into(),
            mesh: umbara_assets::mesh::builtin(mesh).unwrap_or_default(),
            material: white.clone(),
            model,
            prev_model: model,
            tint: [1.0; 4],
            cast_shadows: false,
            receive_shadows: false,
            receive_decals: true,
            id: 1,
            skin: None,
            light: None,
            lightmap: None,
            shadow_only: false,
            layer: 0,
            light_layers: u8::MAX,
            probe_anchor: None,
        };
        let items = vec![
            item("plane", Mat4::IDENTITY),
            item("cube", Mat4::from_translation(Vec3::new(0.0, 0.5, 0.0))),
        ];
        let size = 192usize;
        let mut target = Target::new(&device, [size as u32; 2]);
        for _ in 0..2 {
            renderer.render(&mut target, &view, &items);
        }
        let img = renderer.read_pixels(&target)?;
        let lum = |x: usize, y: usize| f32::from(img.rgba[(y * size + x) * 4 + 1]);
        // Around the cube, where its occlusion shades the floor.
        let (mut noise, mut n) = (0.0, 0);
        for y in size * 11 / 20..size * 4 / 5 {
            for x in size * 3 / 20..size * 17 / 20 {
                let mut mean = 0.0;
                for dy in 0..3 {
                    for dx in 0..3 {
                        mean += lum(x + dx - 1, y + dy - 1);
                    }
                }
                noise += (lum(x, y) - mean / 9.0).abs();
                n += 1;
            }
        }
        Some((img, noise / n as f32))
    }

    /// CORTAO's denoise smooths its noise at every quality (`UMBARA_AO_SHOT=<folder>` saves
    /// the images, to look at).
    #[test]
    fn cortao_denoise_smooths_its_noise() {
        for q in 0..3 {
            let (Some((raw, before)), Some((img, after))) =
                (cortao_floor(q, false), cortao_floor(q, true))
            else {
                return;
            };
            eprintln!("quality {q}: noise {before:.3} -> {after:.3}");
            if let Ok(dir) = std::env::var("UMBARA_AO_SHOT") {
                for (name, i) in [("raw", &raw), ("denoised", &img)] {
                    if let Ok(png) = umbara_assets::pak::encode_png(i) {
                        let _ = std::fs::write(format!("{dir}/ao{q}-{name}.png"), png);
                    }
                }
            }
            assert!(after < before * 0.6, "quality {q}: {before} -> {after}");
        }
    }

    /// The floor beside a long wall seen from straight above, with ambient occlusion `mode`
    /// (low quality, `denoise` or not): it's as occluded all along the wall, so along a row
    /// whatever differs is noise. Returns the variance along the rows of the floor beside
    /// the wall (in bands of 4) and what share of it their 4 × 4 blocks keep.
    fn ao_wall_noise(mode: AmbientOcclusion, denoise: bool) -> Option<(f32, f32)> {
        let (device, queue, _gpu) = device()?;
        let mut renderer = Renderer::new(&device, &queue);
        let proj = glam::camera::rh::proj::directx::orthographic(-2.0, 2.0, -2.0, 2.0, 0.1, 100.0);
        let look = glam::camera::rh::view::look_at_mat4(Vec3::Y * 10.0, Vec3::ZERO, Vec3::NEG_Z);
        let mut view = View::new(look, proj, true, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.8);
        view.quality.bloom = false;
        view.quality.ssr = false;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = mode;
        view.quality.ambient_occlusion_quality = 0;
        view.post.ao_intensity = 4.0;
        view.post.ao_radius = 1.5;
        view.post.ao_denoise = denoise;
        let white = Arc::new(Material {
            key: "white".into(),
            base_color: [1.0; 4],
            smoothness: 0.0,
            ..Default::default()
        });
        let item = |mesh: &str, model: Mat4| DrawItem {
            mesh_key: format!("builtin:{mesh}").into(),
            mesh: umbara_assets::mesh::builtin(mesh).unwrap_or_default(),
            material: white.clone(),
            model,
            prev_model: model,
            tint: [1.0; 4],
            cast_shadows: false,
            receive_shadows: false,
            receive_decals: true,
            id: 1,
            skin: None,
            light: None,
            lightmap: None,
            shadow_only: false,
            layer: 0,
            light_layers: u8::MAX,
            probe_anchor: None,
        };
        // A wall along x through the middle, a metre high, longer than the view.
        let wall = Mat4::from_scale_rotation_translation(
            Vec3::new(20.0, 1.0, 0.4),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, 0.5, 0.0),
        );
        let items = vec![
            item("plane", Mat4::from_scale(Vec3::splat(4.0))),
            item("cube", wall),
        ];
        let size = 256usize;
        let mut target = Target::new(&device, [size as u32; 2]);
        for _ in 0..2 {
            renderer.render(&mut target, &view, &items);
        }
        let img = renderer.read_pixels(&target)?;
        if let Ok(dir) = std::env::var("UMBARA_AO_SHOT")
            && let Ok(png) = umbara_assets::pak::encode_png(&img)
        {
            let _ = std::fs::write(format!("{dir}/ao-wall-{mode:?}-{denoise}.png"), png);
        }
        let lum = |x: usize, y: usize| f32::from(img.rgba[(y * size + x) * 4 + 1]);
        // The wall covers rows 115 to 141; the floor's rows below it.
        let (mut pixels, mut blocks) = (0.0, 0.0);
        let xs = 16..size - 16;
        for band in (144..176).step_by(4) {
            let all: Vec<f32> = (band..band + 4)
                .flat_map(|y| xs.clone().map(move |x| (x, y)))
                .map(|(x, y)| lum(x, y))
                .collect();
            let mean = all.iter().sum::<f32>() / all.len() as f32;
            pixels += all.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / all.len() as f32;
            let means: Vec<f32> =
                all.chunks(xs.len())
                    .fold(vec![0.0; xs.len() / 4], |mut m, row| {
                        for (i, block) in row.chunks(4).enumerate() {
                            m[i] += block.iter().sum::<f32>() / 16.0;
                        }
                        m
                    });
            let m = means.iter().sum::<f32>() / means.len() as f32;
            blocks += means.iter().map(|v| (v - m) * (v - m)).sum::<f32>() / means.len() as f32;
        }
        Some((pixels / 8.0, blocks / pixels.max(1e-6)))
    }

    /// Ambient occlusion's grain is blue noise: its blurs leave less of it than of white
    /// noise (`UMBARA_AO_SHOT=<folder>` saves the images). Measured with white noise in its
    /// place: CORTAO's denoise left 8.2% of its raw noise (blue: 6.0%); GTAO, whose blur is
    /// always on, kept a variance of 14.4 (blue: 8.7).
    #[test]
    fn ambient_occlusion_noise_is_blue() {
        let (Some((raw, _)), Some((smooth, _))) = (
            ao_wall_noise(AmbientOcclusion::Cortao, false),
            ao_wall_noise(AmbientOcclusion::Cortao, true),
        ) else {
            return;
        };
        let left = smooth / raw.max(1e-6);
        eprintln!("CORTAO: raw {raw:.1}, denoised {smooth:.1}: {left:.3} left");
        assert!(raw > 100.0, "there is noise to measure ({raw})");
        assert!(left < 0.07, "CORTAO's denoise left {left} of its noise");
        let Some((gtao, _)) = ao_wall_noise(AmbientOcclusion::Gtao, true) else {
            return;
        };
        eprintln!("GTAO: {gtao:.1}");
        assert!(gtao < 11.0, "GTAO's noise: {gtao}");
    }

    /// At half resolution, ambient occlusion shades the floor around the cube as it does at
    /// full, and its shade doesn't spill over the cube's edges onto the cube.
    #[test]
    fn half_resolution_ao_looks_like_full() {
        for mode in [AmbientOcclusion::Cortao, AmbientOcclusion::Gtao] {
            let (Some((full, _)), Some((half, _))) = (
                ao_floor(mode, 1, true, false),
                ao_floor(mode, 1, true, true),
            ) else {
                return;
            };
            if let Ok(dir) = std::env::var("UMBARA_AO_SHOT") {
                for (name, i) in [("full", &full), ("half", &half)] {
                    if let Ok(png) = umbara_assets::pak::encode_png(i) {
                        let _ = std::fs::write(format!("{dir}/ao-{mode:?}-{name}.png"), png);
                    }
                }
            }
            let size = 192usize;
            let lum = |img: &umbara_assets::ImageData, x: usize, y: usize| {
                f32::from(img.rgba[(y * size + x) * 4 + 1])
            };
            // How much darker the floor is beside the cube than out in the open, and how far
            // the two images are apart, pixel by pixel.
            let shade = |img| {
                let mean = |x0: usize, x1: usize, y0: usize, y1: usize| {
                    let mut sum = 0.0;
                    for y in y0..y1 {
                        for x in x0..x1 {
                            sum += lum(img, x, y);
                        }
                    }
                    sum / ((x1 - x0) * (y1 - y0)) as f32
                };
                mean(4, 24, 170, 188) - mean(size / 2 - 10, size / 2 + 10, 124, 132)
            };
            let mut diff = 0.0;
            let mut worst = 0.0f32;
            for y in 0..size {
                for x in 0..size {
                    let d = (lum(&full, x, y) - lum(&half, x, y)).abs();
                    diff += d;
                    worst = worst.max(d);
                }
            }
            let diff = diff / (size * size) as f32;
            let (sf, sh) = (shade(&full), shade(&half));
            eprintln!("{mode:?}: shade {sf:.1} / {sh:.1}, difference {diff:.2} (worst {worst})");
            assert!(
                sf > 8.0 && (sh - sf).abs() < sf * 0.5,
                "{mode:?}: shade {sf} / {sh}"
            );
            assert!(diff < 3.0, "{mode:?}: {diff}");
        }
    }

    /// A probe baked in front of the red cube sees red towards it, black away from it.
    #[test]
    fn probes_bake_what_surrounds_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let (view, items) = red_cube_view();
        let Some(probe) = renderer.bake_probe(&view, &items, Vec3::new(0.0, 0.0, 2.0), u32::MAX)
        else {
            unreachable!("the probe reads back");
        };
        assert_eq!(
            probe.data.len(),
            probes::ProbeImage::expected_len(probe.size, probe.mips)
        );
        let half = |h: u16| {
            let e = (h >> 10) & 0x1f;
            let m = f32::from(h & 0x3ff);
            match e {
                0 => m * 2f32.powi(-24),
                31 => f32::INFINITY,
                _ => (1.0 + m / 1024.0) * 2f32.powi(i32::from(e) - 15),
            }
        };
        // Mip 0, the centre texel of face `f`.
        let s = probe.size as usize;
        let texel = |f: usize| {
            let i = (f * s * s + (s / 2) * s + s / 2) * 4;
            [
                half(probe.data[i]),
                half(probe.data[i + 1]),
                half(probe.data[i + 2]),
            ]
        };
        let towards = texel(5);
        assert!(
            towards[0] > 0.05 && towards[1] < towards[0] * 0.5,
            "-Z sees the red cube: {towards:?}"
        );
        let away = texel(4);
        assert!(away[0] < 0.01, "+Z sees the black background: {away:?}");
    }

    /// A realtime probe captures what's around it while drawing: a mirror-like cube in its
    /// box reflects a green wall behind the camera, where without it it reflects the sky.
    #[test]
    fn realtime_probes_capture_what_surrounds_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        // No light: its highlight on the mirror would hide what it reflects.
        view.lights.clear();
        items[0].material = Arc::new(Material {
            key: "chrome".into(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 1.0,
            smoothness: 1.0,
            ..Default::default()
        });
        let mut wall = items[0].clone();
        wall.model = Mat4::from_scale_rotation_translation(
            Vec3::new(20.0, 20.0, 0.5),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, 0.0, 8.0),
        );
        wall.material = Arc::new(Material {
            key: "green".into(),
            shading: Shading::Unlit,
            base_color: [0.0, 1.0, 0.0, 1.0],
            ..Default::default()
        });
        wall.id = 8;
        items.push(wall);
        // How much greener than red the mirror's middle is.
        let mut green = |probes: Vec<Probe>| -> i32 {
            view.probes = probes;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let i = (32 * 64 + 32) * 4;
            i32::from(img.rgba[i + 1]) - i32::from(img.rgba[i])
        };
        let without = green(Vec::new());
        let probe = Probe {
            image: None,
            realtime: Some(0),
            blend: 1.0,
            key: "realtime:1".into(),
            center: Vec3::new(0.0, 0.0, 1.0),
            half_size: Vec3::splat(5.0),
            box_projection: false,
            importance: 1.0,
            intensity: 1.0,
            culling_mask: u32::MAX,
        };
        let with = green(vec![probe.clone()]);
        assert!(without < 30, "the sky alone: {without}");
        assert!(with > 150, "the wall in the mirror: {with}");
        // Captured once: the next frames reuse it.
        let again = green(vec![probe.clone()]);
        assert_eq!(again, with);
        // Its culling mask without the wall's layer: the sky alone again.
        let blind = green(vec![Probe {
            key: "realtime:2".into(),
            culling_mask: !1,
            ..probe.clone()
        }]);
        assert!(blind < 30, "the wall left out: {blind}");
        let mut green = |probes: Vec<Probe>| {
            view.probes = probes;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let i = (32 * 64 + 32) * 4;
            let g = i32::from(img.rgba[i + 1]) - i32::from(img.rgba[i]);
            (g, renderer.probes.texture().clone())
        };
        // Captured again each frame (its count moving on), beside another due the same frame:
        // the capture's faces (views with no probes) leave the array alone (it was made
        // again, every baked probe written again), and both captures reach it.
        let both = |n: u64| {
            vec![
                Probe {
                    realtime: Some(n),
                    ..probe.clone()
                },
                Probe {
                    key: "realtime:3".into(),
                    realtime: Some(n),
                    center: Vec3::new(0.0, 0.0, -30.0),
                    ..probe.clone()
                },
            ]
        };
        let (_, made) = green(both(1));
        for n in 2..4 {
            let (g, array) = green(both(n));
            assert!(g > 150, "the wall in the mirror: {g}");
            assert!(array == made, "the same array");
        }
    }

    /// A realtime probe's faces don't draw the view's mirror (from their own place, into
    /// the mirror image the view then shows), nor step its particles or light probes.
    #[test]
    fn probe_faces_leave_the_views_mirror_alone() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.planar = Some(Box::new(PlanarView {
            view: view.mirrored(Vec3::new(0.0, -1.0, 0.0), Vec3::Y, 0.0),
            mirror: 99,
            intensity: 1.0,
            scale: 1.0,
            blur: 0.0,
        }));
        view.probes = vec![Probe {
            image: None,
            realtime: Some(0),
            blend: 1.0,
            key: "realtime:mirror".into(),
            center: Vec3::new(0.0, 0.0, 1.0),
            half_size: Vec3::splat(5.0),
            box_projection: false,
            importance: 1.0,
            intensity: 1.0,
            culling_mask: u32::MAX,
        }];
        renderer.render(&mut target, &view, &items);
        assert!(renderer.captured.contains_key("realtime:mirror"));
        assert_eq!(
            renderer.planar_target.as_ref().map(|t| t.size),
            Some([64, 64]),
            "the mirror image is the view's"
        );
    }

    /// Fog seen through an orthographic camera thickens with depth, not with how far from the
    /// image's middle: a wall facing it is as fogged at its corners as in its middle.
    #[test]
    fn orthographic_fog_follows_depth() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut look = |orthographic: bool| {
            let (_, mut items) = red_cube_view();
            let eye = Vec3::new(0.0, 0.0, 3.0);
            let proj = if orthographic {
                glam::camera::rh::proj::directx::orthographic(-2.0, 2.0, -2.0, 2.0, 0.1, 100.0)
            } else {
                glam::camera::rh::proj::directx::perspective(1.2, 1.0, 0.1, 100.0)
            };
            let (mut view, _) = red_cube_view();
            let lights = std::mem::take(&mut view.lights);
            view = View::new(Mat4::from_translation(-eye), proj, orthographic, 0.1, 100.0);
            view.lights = lights;
            view.clear = Clear::Color(Vec3::ZERO);
            view.quality.anti_aliasing = AntiAliasing::None;
            view.environment.fog = Some(Fog {
                mode: FogMode::Linear,
                color: Vec3::new(1.0, 0.0, 0.0),
                density: 0.0,
                start: 2.0,
                end: 4.0,
            });
            items[0].mesh = plane.clone();
            items[0].mesh_key = "builtin:plane".into();
            items[0].model = Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                * Mat4::from_scale(Vec3::splat(20.0));
            items[0].material = Arc::new(Material {
                key: "grey".into(),
                base_color: [0.0, 0.5, 0.5, 1.0],
                ..Default::default()
            });
            let mut target = Target::new(&device, [32, 32]);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            // Red: the fog's share, in the middle and a corner.
            let red = |x: usize, y: usize| i32::from(img.rgba[(y * 32 + x) * 4]);
            (red(16, 16), red(1, 1))
        };
        let (middle, corner) = look(true);
        assert!(middle > 40 && middle < 230, "half fogged: {middle}");
        assert!((middle - corner).abs() <= 6, "{middle} {corner}");
        // A perspective camera's corners are farther: more fogged.
        let (middle, corner) = look(false);
        assert!(corner > middle + 20, "{middle} {corner}");
    }

    /// A sky's detail finer than the environment's texels (a thin bright line in a wide HDRI)
    /// lights the scene the same however the sky is turned: not met by some turns, missed by
    /// others.
    #[test]
    fn fine_hdri_detail_lights_the_same_turned() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let (w, h) = (4096usize, 32usize);
        let mut px = vec![0.0f32; w * h * 4];
        for y in 0..h {
            for x in [0, 1] {
                let i = (y * w + x) * 4;
                px[i..i + 4].copy_from_slice(&[60.0, 60.0, 60.0, 1.0]);
            }
        }
        let image = Arc::new(ImageData::from_hdr(w as u32, h as u32, &px));
        let mut target = Target::new(&device, [32, 32]);
        let lit: Vec<u8> = (0..8)
            .map(|k| {
                let (mut view, mut items) = red_cube_view();
                view.lights.clear();
                view.quality.anti_aliasing = AntiAliasing::None;
                view.post.tonemapper = Tonemapper::None;
                view.environment.sky = SkyMode::Hdri;
                view.environment.hdri = Some(Texture {
                    key: "line".into(),
                    image: image.clone(),
                    import: Default::default(),
                });
                // Turned by an eighth of the environment's texel at a time.
                view.environment.hdri_rotation = k as f32 * 0.0015;
                items[0].material = Arc::new(Material {
                    key: "white".into(),
                    ..Default::default()
                });
                renderer.render(&mut target, &view, &items);
                let Some(img) = renderer.read_pixels(&target) else {
                    unreachable!()
                };
                img.rgba[(16 * 32 + 16) * 4]
            })
            .collect();
        let (lo, hi) = (lit.iter().min(), lit.iter().max());
        let (Some(&lo), Some(&hi)) = (lo, hi) else {
            unreachable!()
        };
        assert!(hi > 20, "lit by the line: {lit:?}");
        assert!(u32::from(lo) * 10 >= u32::from(hi) * 8, "{lit:?}");
    }

    /// An HDR sky keeps values above 1: darkened by three stops, a sky of 4 still shows
    /// brighter than the brightest an 8-bit image can be.
    #[test]
    fn hdri_skies_keep_their_range() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let sky = |key: &str, image: ImageData| {
            let (mut view, _) = red_cube_view();
            view.clear = Clear::Sky;
            view.environment.sky = SkyMode::Hdri;
            view.environment.hdri = Some(Texture {
                key: key.to_owned(),
                image: Arc::new(image),
                import: Default::default(),
            });
            view.post.exposure = -3.0;
            view
        };
        let mut corner = |view: &View| {
            let mut target = Target::new(&device, [32, 32]);
            renderer.render(&mut target, view, &[]);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("readback works");
            };
            u32::from(img.rgba[(2 * 32 + 2) * 4])
        };
        let white = ImageData {
            width: 2,
            height: 2,
            rgba: vec![255; 16],
            ..Default::default()
        };
        let bright = ImageData::from_hdr(2, 2, &[4.0; 16]);
        let (ldr, hdr) = (corner(&sky("white", white)), corner(&sky("bright", bright)));
        assert!(hdr > ldr + 40, "HDR {hdr} vs 8-bit {ldr}");
    }

    /// A view of the sky from 2 m up, looking along +X a little up, its sun `elevation`
    /// degrees up ahead (or `behind`), and its pixels (RGBA, 128 x 64).
    fn physical_sky(
        renderer: &mut Renderer,
        device: &wgpu::Device,
        elevation: f32,
        behind: bool,
        clouds: Option<types::Clouds>,
        name: &str,
    ) -> ImageData {
        physical_sky_at(renderer, device, elevation, behind, clouds, 30.0, name)
    }

    fn physical_sky_at(
        renderer: &mut Renderer,
        device: &wgpu::Device,
        elevation: f32,
        behind: bool,
        clouds: Option<types::Clouds>,
        time: f32,
        name: &str,
    ) -> ImageData {
        let eye = Vec3::new(0.0, 2.0, 0.0);
        let look = glam::camera::rh::view::look_to_mat4(
            eye,
            Vec3::new(1.0, 0.25, 0.0).normalize(),
            Vec3::Y,
        );
        let proj = glam::camera::rh::proj::directx::perspective(1.3, 2.0, 0.1, 1000.0);
        let mut view = View::new(look, proj, false, 0.1, 1000.0);
        view.clear = Clear::Sky;
        let e = elevation.to_radians();
        let ahead = if behind { -1.0 } else { 1.0 };
        let toward = Vec3::new(e.cos() * ahead, e.sin(), 0.2).normalize();
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: -toward,
            color: Vec3::splat(3.0),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::Z,
            size: glam::Vec2::ZERO,
            shadow: None,
            layers: u8::MAX,
            cookie: None,
        });
        view.environment.sky = SkyMode::Physical;
        view.environment.sun = (-toward, Vec3::splat(3.0));
        view.environment.clouds = clouds;
        view.quality.bloom = false;
        view.time = time;
        let mut target = Target::new(device, [128, 64]);
        renderer.render(&mut target, &view, &[]);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("readback works");
        };
        // To look at: UMBARA_SKY_PNG=<folder>.
        if let Ok(dir) = std::env::var("UMBARA_SKY_PNG")
            && let Ok(png) = umbara_assets::pak::encode_png(&img)
        {
            let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), png);
        }
        img
    }

    fn px(img: &ImageData, x: u32, y: u32) -> [f32; 3] {
        let i = ((y * img.width + x) * 4) as usize;
        [0, 1, 2].map(|k| f32::from(img.rgba[i + k]))
    }

    /// The mean of a band of rows.
    fn band(img: &ImageData, rows: std::ops::Range<u32>) -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut n = 0.0;
        for y in rows {
            for x in 0..img.width {
                let p = px(img, x, y);
                for k in 0..3 {
                    sum[k] += p[k];
                }
                n += 1.0;
            }
        }
        sum.map(|v| v / n)
    }

    /// The physical sky: blue overhead at noon, paler towards the horizon; red and orange
    /// round a setting sun, blue still away from it; dark at night.
    #[test]
    fn the_physical_sky_is_blue_by_day_red_at_sunset_and_dark_at_night() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let noon = physical_sky(&mut renderer, &device, 60.0, true, None, "noon");
        let top = band(&noon, 0..6);
        let low = band(&noon, 40..44);
        assert!(top[2] > top[1] && top[1] > top[0], "blue overhead: {top:?}");
        assert!(top[2] > 90.0, "and bright: {top:?}");
        let sat = |c: [f32; 3]| c[2] / c[0].max(1.0);
        assert!(sat(low) < sat(top), "paler low: {low:?} vs {top:?}");
        let dusk = physical_sky(&mut renderer, &device, 2.0, false, None, "dusk");
        // Round the sun (ahead, low, a little to the side).
        let near_sun = px(&dusk, 70, 40);
        assert!(
            near_sun[0] > near_sun[2] * 1.3,
            "warm by the sun: {near_sun:?}"
        );
        let away = physical_sky(&mut renderer, &device, 2.0, true, None, "dusk-away");
        let a = band(&away, 0..6);
        assert!(a[2] > a[0], "blue away from it: {a:?}");
        let night = physical_sky(&mut renderer, &device, -12.0, false, None, "night");
        let n = band(&night, 0..44);
        assert!(n.iter().all(|v| *v < 25.0), "dark: {n:?}");
    }

    /// Clouds over the physical sky: white and grey patches over the blue, moving with the
    /// wind; none with no coverage.
    #[test]
    fn clouds_cover_the_physical_sky_and_drift() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let clear = physical_sky(&mut renderer, &device, 50.0, true, None, "clear");
        let cloudy = types::Clouds {
            coverage: 0.7,
            ..Default::default()
        };
        let sky = physical_sky(&mut renderer, &device, 50.0, true, Some(cloudy), "cloudy");
        // Clouds: less blue than red where they are; the sky's own pixels all bluer.
        let greyish = |img: &ImageData| {
            (0..36)
                .flat_map(|y| (0..img.width).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let p = px(img, x, y);
                    p[2] < p[0] * 1.25 && p[0] > 60.0
                })
                .count()
        };
        assert_eq!(greyish(&clear), 0, "a clear sky is blue");
        let covered = greyish(&sky);
        assert!(
            covered > 128 * 36 / 10,
            "clouds over a tenth of it at least: {covered}"
        );
        assert!(covered < 128 * 36, "not all of it: {covered}");
        let none = types::Clouds {
            coverage: 0.0,
            ..Default::default()
        };
        let empty = physical_sky(&mut renderer, &device, 50.0, true, Some(none), "none");
        assert_eq!(greyish(&empty), 0);
        // A minute later the wind (10 m/s) has moved them on: another sky.
        let later = physical_sky_at(
            &mut renderer,
            &device,
            50.0,
            true,
            Some(cloudy),
            90.0,
            "later",
        );
        let moved = (0..36)
            .flat_map(|y| (0..128).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let (a, b) = (px(&sky, x, y), px(&later, x, y));
                (a[0] - b[0]).abs() > 20.0
            })
            .count();
        assert!(moved > 128 * 36 / 20, "drifted: {moved}");
        // More coverage, more cloud.
        let more = types::Clouds {
            coverage: 0.95,
            ..Default::default()
        };
        let overcast = physical_sky(&mut renderer, &device, 50.0, true, Some(more), "overcast");
        let blue = |img: &ImageData| {
            (0..24)
                .flat_map(|y| (0..img.width).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let p = px(img, x, y);
                    p[2] > p[0] * 2.2
                })
                .count()
        };
        assert!(
            blue(&overcast) * 3 < blue(&sky),
            "less sky shows: {} for {}",
            blue(&overcast),
            blue(&sky)
        );
    }

    /// The ground seen from above under a physical sky's clouds: shaded under them (the sun's
    /// light through the cloud's shadow, its cookie), evenly lit with their shadows off.
    #[test]
    fn clouds_shade_the_ground() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut ground = |clouds: types::Clouds, time: f32, name: &str| {
            let (cube, mut items) = red_cube_view();
            let eye = Vec3::new(0.0, 1200.0, 0.0);
            let look = glam::camera::rh::view::look_to_mat4(eye, Vec3::NEG_Y, Vec3::Z);
            let proj = glam::camera::rh::proj::directx::perspective(1.3, 1.0, 1.0, 5000.0);
            let mut view = View::new(look, proj, false, 1.0, 5000.0);
            view.lights = cube.lights.clone();
            view.environment = cube.environment.clone();
            view.quality = cube.quality;
            view.clear = Clear::Sky;
            let toward = Vec3::new(0.3, 1.0, 0.2).normalize();
            view.lights[0].direction = -toward;
            view.environment.sky = SkyMode::Physical;
            view.environment.sun = (-toward, Vec3::splat(3.0));
            view.environment.clouds = Some(clouds);
            view.time = time;
            let Some(plane) = umbara_assets::mesh::builtin("plane") else {
                unreachable!()
            };
            items[0].mesh_key = "builtin:plane".into();
            items[0].mesh = plane;
            items[0].model = Mat4::from_scale(Vec3::new(600.0, 1.0, 600.0));
            items[0].material = Arc::new(Material {
                key: "grey".into(),
                base_color: [0.5, 0.5, 0.5, 1.0],
                smoothness: 0.0,
                ..Default::default()
            });
            let mut target = Target::new(&device, [64, 64]);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            if let Ok(dir) = std::env::var("UMBARA_SKY_PNG")
                && let Ok(png) = umbara_assets::pak::encode_png(&img)
            {
                let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), png);
            }
            img
        };
        let spread = |img: &ImageData| {
            let mut v: Vec<f32> = (0..64)
                .flat_map(|y| (0..64).map(move |x| (x, y)))
                .map(|(x, y)| px(img, x, y)[1])
                .collect();
            v.sort_by(f32::total_cmp);
            (v[v.len() / 10], v[v.len() / 2], v[v.len() * 9 / 10])
        };
        let clouds = types::Clouds {
            coverage: 0.6,
            shadows: 1.0,
            ..Default::default()
        };
        let (lo, _, hi) = spread(&ground(clouds, 30.0, "shaded"));
        assert!(hi > lo * 1.5, "sun and shade: {lo} {hi}");
        let (lo_off, mid_off, hi_off) = spread(&ground(
            types::Clouds {
                shadows: 0.0,
                ..clouds
            },
            30.0,
            "unshaded",
        ));
        assert!(hi_off - lo_off < 6.0, "even: {lo_off} {hi_off}");
        assert!(
            mid_off >= hi - 6.0,
            "as bright as the sunlit bits: {mid_off} {hi}"
        );
        // The wind (along +X, 50 m/s) carries the shadows its way: ten seconds on, 500 m,
        // about 17 pixels (the camera looks down, its right towards -X).
        let windy = types::Clouds {
            wind: glam::Vec2::new(50.0, 0.0),
            ..clouds
        };
        let (a, b) = (ground(windy, 30.0, "wind-a"), ground(windy, 40.0, "wind-b"));
        let differs = |shift: i32| {
            let mut sum = 0.0;
            for y in 8..56 {
                for x in 20..44 {
                    let ax = (x as i32 - shift) as u32;
                    sum += (px(&b, x, y)[1] - px(&a, ax, y)[1]).abs();
                }
            }
            sum
        };
        let Some(best) = (-20..=20).min_by(|&p, &q| differs(p).total_cmp(&differs(q))) else {
            unreachable!()
        };
        assert!((-21..=-13).contains(&best), "moved with the wind: {best}");
    }

    /// A device with ray queries (`None`: the GPU has none, or no GPU).
    fn ray_query_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
        if !adapter
            .features()
            .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
        {
            eprintln!("no ray queries on this GPU");
            return None;
        }
        let mut d = wgpu::DeviceDescriptor {
            required_limits: gpu::limits(&adapter.limits()),
            ..Default::default()
        };
        gpu::add_ray_query(&adapter, &mut d);
        pollster::block_on(adapter.request_device(&d)).ok()
    }

    /// The sun's shadows traced: seen from straight above (10 m up), a floor with a box held
    /// over it, east, and a shadow-only box (which rays don't meet), west; the sun from the
    /// south, its shadows `distance` far. Returns how dark the floor is (0 to 255) north of
    /// each box, where their shadows fall, and between them, in the light.
    fn traced_sun_shade(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        traced: bool,
        distance: f32,
    ) -> [f32; 3] {
        let mut renderer = Renderer::new(device, queue);
        let proj = glam::camera::rh::proj::directx::orthographic(-4.0, 4.0, -4.0, 4.0, 0.1, 100.0);
        let look = glam::camera::rh::view::look_at_mat4(Vec3::Y * 10.0, Vec3::ZERO, Vec3::NEG_Z);
        let mut view = View::new(look, proj, true, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.05);
        view.quality.bloom = false;
        view.quality.ssr = false;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.shadow_distance = distance;
        view.quality.ray_tracing = true;
        view.quality.ray_traced_shadows = traced;
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            // From the south (+z), 45 degrees up: shadows fall a box's height north of it.
            direction: Vec3::new(0.0, -1.0, -1.0).normalize(),
            color: Vec3::splat(2.0),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: Some(LightShadow {
                contact: 0.0,
                filter: ShadowFilter::Hard,
                strength: 1.0,
                bias: 0.05,
                normal_bias: 0.4,
                size: 0.0,
            }),
            layers: u8::MAX,
            cookie: None,
        });
        let white = Arc::new(Material {
            key: "white".into(),
            base_color: [1.0; 4],
            smoothness: 0.0,
            ..Default::default()
        });
        let item = |mesh: &str, model: Mat4, shadow_only: bool| DrawItem {
            mesh_key: format!("builtin:{mesh}").into(),
            mesh: umbara_assets::mesh::builtin(mesh).unwrap_or_default(),
            material: white.clone(),
            model,
            prev_model: model,
            tint: [1.0; 4],
            cast_shadows: true,
            receive_shadows: true,
            receive_decals: true,
            id: 1,
            skin: None,
            light: None,
            lightmap: None,
            shadow_only,
            layer: 0,
            light_layers: u8::MAX,
            probe_anchor: None,
        };
        // Boxes a metre wide, their middles 1.5 m up: shadows 1 to 2 m north of them.
        let boxed = |x: f32| Mat4::from_translation(Vec3::new(x, 1.5, 0.0));
        let items = vec![
            item("plane", Mat4::from_scale(Vec3::splat(8.0)), false),
            item("cube", boxed(2.0), false),
            item("cube", boxed(-2.0), true),
        ];
        let size = 128usize;
        let mut target = Target::new(device, [size as u32; 2]);
        for _ in 0..4 {
            renderer.render(&mut target, &view, &items);
        }
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("readback works");
        };
        // A pixel is 1/16 m; north (-z) is up in the image.
        let at = |x: f32, z: f32| {
            let (px, py) = (((x + 4.0) * 16.0) as usize, ((z + 4.0) * 16.0) as usize);
            let mut sum = 0.0;
            for y in py - 2..py + 2 {
                for x in px - 2..px + 2 {
                    sum += f32::from(img.rgba[(y * size + x) * 4 + 1]);
                }
            }
            sum / 16.0
        };
        [at(2.0, -1.5), at(-2.0, -1.5), at(0.0, -1.5)]
    }

    /// The sun's traced shadows fall where its cascades don't reach (past their distance),
    /// and what rays don't meet (here a shadow-only caster; skinned and transparent ones too)
    /// still casts into its cascades.
    #[test]
    fn traced_sun_shadows_reach_past_the_cascades() {
        let gpu = gpu_lock();
        let Some((device, queue)) = ray_query_device() else {
            return;
        };
        // The camera 10 m over the floor; the cascades 5 m from it: none on the floor.
        let [traced, other, lit] = traced_sun_shade(&device, &queue, true, 5.0);
        assert!(
            traced < lit * 0.5,
            "shadowed past the cascades: {traced} vs {lit}"
        );
        assert!(
            other > lit * 0.9,
            "the shadow-only box needs the cascades: {other}"
        );
        let [cascades, _, lit] = traced_sun_shade(&device, &queue, false, 5.0);
        assert!(
            cascades > lit * 0.9,
            "untraced: none past the cascades ({cascades})"
        );
        // Cascades reaching the floor: the traced box shadows it once, the other through them.
        let [traced, other, lit] = traced_sun_shade(&device, &queue, true, 50.0);
        assert!(traced < lit * 0.5, "traced: {traced} vs {lit}");
        assert!(other < lit * 0.5, "in the cascades: {other} vs {lit}");
        drop(gpu);
    }

    /// Per-pixel global illumination on ray-tracing hardware (its shaders trace with ray
    /// queries there): the sun on a red wall lights the floor beside it red.
    #[test]
    fn per_pixel_gi_traces_on_ray_tracing_hardware() {
        let gpu = gpu_lock();
        let Some((device, queue)) = ray_query_device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [48, 48]);
        let eye = Vec3::new(0.0, 2.0, 4.0);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(look, proj, false, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.05);
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::splat(0.05);
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::new(1.0, -1.0, 0.0).normalize(),
            color: Vec3::splat(1.5),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        });
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(0.6));
        floor.prev_model = floor.model;
        floor.id = 1;
        floor.material = Arc::new(Material {
            key: "grey".into(),
            base_color: [0.4, 0.4, 0.4, 1.0],
            ..Default::default()
        });
        let mut wall = items[0].clone();
        wall.model = Mat4::from_translation(Vec3::new(2.0, 1.0, 0.0))
            * Mat4::from_scale(Vec3::new(0.2, 2.0, 6.0));
        wall.prev_model = wall.model;
        wall.id = 2;
        let all = [floor, wall];
        let mut red = |view: &View| {
            let mut last = 0i64;
            for _ in 0..20 {
                renderer.render(&mut target, view, &all);
                let Some(img) = renderer.read_pixels(&target) else {
                    unreachable!()
                };
                last = img.rgba[(36 * 48 + 30) * 4..]
                    .chunks(4)
                    .take(8)
                    .map(|p| i64::from(p[0]) - i64::from(p[1]))
                    .sum();
            }
            last
        };
        let off = red(&view);
        view.realtime_gi = Some(RealtimeGi {
            spacing: 1.0,
            intensity: 1.0,
            keep: 0.5,
            update: true,
            bounds: None,
            per_pixel: true,
        });
        let on = red(&view);
        assert!(on > off + 40, "{off} -> {on}");
        drop(gpu);
    }

    /// A point light's six shadow tiles are drawn once, kept while nothing moves, and drawn
    /// again when a caster does.
    #[test]
    fn point_light_shadows_are_kept_while_nothing_moves() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        view.lights.push(Light {
            kind: LightKind::Point,
            position: Vec3::new(0.0, 2.0, 0.0),
            direction: Vec3::NEG_Y,
            color: Vec3::splat(3.0),
            range: 8.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: Some(LightShadow {
                contact: 0.0,
                filter: ShadowFilter::Soft,
                strength: 1.0,
                bias: 0.05,
                normal_bias: 0.4,
                size: 0.1,
            }),
            layers: u8::MAX,
            cookie: None,
        });
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.shadows.redrawn, 6, "drawn the first time");
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.shadows.redrawn, 0, "kept");
        items[0].model = Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0));
        renderer.render(&mut target, &view, &items);
        // Only the face looking down sees it: the other five keep what they drew.
        assert_eq!(renderer.shadows.redrawn, 1, "the cube moved");
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.shadows.redrawn, 0);
        // Posed again in place (a skinned mesh): same key, a new revision.
        let mut posed = (*items[0].mesh).clone();
        posed.revision += 1;
        items[0].mesh = Arc::new(posed);
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.shadows.redrawn, 1, "the mesh moved its vertices");
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.shadows.redrawn, 0);
        // Imported again under its key: another mesh, its revisions started over.
        let Some(sphere) = umbara_assets::mesh::builtin("sphere") else {
            unreachable!()
        };
        let mut again = (*sphere).clone();
        again.revision = items[0].mesh.revision;
        items[0].mesh = Arc::new(again);
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.shadows.redrawn, 1, "another mesh of the same key");
        let Some(cube) = umbara_assets::mesh::builtin("cube") else {
            unreachable!()
        };
        items[0].mesh = cube;
        renderer.render(&mut target, &view, &items);
        // Still drawn right: the red cube in the middle.
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let i = (32 * 64 + 32) * 4;
        assert!(img.rgba[i] > 100, "{:?}", &img.rgba[i..i + 3]);
        // Two lights, and two views (split screen, a mirror) whose eyes order them the other
        // way: each tile is kept where it was drawn (both views drew all twelve, each frame).
        let Some(mut other) = view.lights.last().copied() else {
            unreachable!()
        };
        other.position = Vec3::new(0.0, 2.0, -4.0);
        view.lights.push(other);
        let mut near_first = view.clone();
        near_first.eye = Vec3::new(0.0, 2.0, 1.0);
        let mut far_first = view.clone();
        far_first.eye = Vec3::new(0.0, 2.0, -5.0);
        for round in 0..3 {
            renderer.render(&mut target, &near_first, &items);
            let a = renderer.shadows.redrawn;
            renderer.render(&mut target, &far_first, &items);
            let b = renderer.shadows.redrawn;
            if round > 0 {
                assert_eq!((a, b), (0, 0), "kept across the views");
            }
        }
    }

    /// A double-sided sheet seen from behind, lit on its front: its back faces dark as the
    /// side away from the light, or lit as the front when the material says so (foliage).
    #[test]
    fn back_faces_are_lit_as_their_material_says() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        // The light shines towards the camera: on the sheet's front, which faces away.
        view.lights[0].direction = Vec3::new(0.0, 0.0, 1.0);
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        items[0].mesh = plane;
        items[0].mesh_key = "builtin:plane".into();
        items[0].model = Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
            * Mat4::from_scale(Vec3::splat(0.4));
        let mut red = |same: bool| -> u8 {
            items[0].material = Arc::new(Material {
                key: format!("sheet-{same}"),
                base_color: [1.0, 0.0, 0.0, 1.0],
                double_sided: true,
                same_back_faces: same,
                specular_highlights: false,
                reflections: false,
                ..Default::default()
            });
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba[(32 * 64 + 32) * 4]
        };
        let flipped = red(false);
        let same = red(true);
        assert!(flipped < 40, "the side away from the light: {flipped}");
        assert!(same > 120, "lit as its front: {same}");
    }

    /// A frame's draws are counted as they're recorded: copies of a cube in one material are
    /// one instanced draw a pass (the prepass and the opaque one), another material another
    /// draw and group, and a sun with shadows draws the casters into its cascades too.
    #[test]
    fn draws_are_counted_as_recorded() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        // (One draw a batch: as the CPU culls.)
        renderer.gpu_culling = false;
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        let tris = items[0].mesh.indices.len() as u64 / 3;
        let mut cubes: Vec<DrawItem> = (0..3)
            .map(|i| {
                let mut c = items[0].clone();
                c.id = 10 + i;
                c.model = Mat4::from_translation(Vec3::new(i as f32 - 1.0, 0.0, -2.0))
                    * Mat4::from_scale(Vec3::splat(0.3));
                c
            })
            .collect();
        let frame =
            |renderer: &mut Renderer, target: &mut Target, view: &View, items: &[DrawItem]| {
                renderer.begin_timing(target);
                renderer.render(target, view, items);
                renderer.end_timing(target);
                target.draw_stats()
            };
        let s = frame(&mut renderer, &mut target, &view, &cubes);
        assert_eq!(s.views, 1);
        assert_eq!((s.main.draws, s.main.calls), (2, 2), "{s:?}");
        assert_eq!(s.main.instances, 6);
        assert_eq!(s.main.triangles, 6 * tris);
        assert_eq!(s.main.pipelines, 2);
        assert_eq!(s.material_groups, 1);
        assert_eq!(s.shadows, PassStats::default(), "no light casts");
        assert_eq!(s.objects_written, 3);

        let mut blue = cubes[2].clone();
        blue.material = Arc::new(Material {
            key: "blue".into(),
            base_color: [0.0, 0.0, 1.0, 1.0],
            ..Default::default()
        });
        cubes[2] = blue;
        view.lights[0].shadow = Some(LightShadow {
            contact: 0.0,
            filter: ShadowFilter::Hard,
            strength: 1.0,
            bias: 0.05,
            normal_bias: 0.4,
            size: 0.0,
        });
        let s = frame(&mut renderer, &mut target, &view, &cubes);
        assert_eq!(s.main.draws, 4, "a draw a material a pass: {s:?}");
        assert_eq!(s.main.instances, 6);
        assert_eq!(s.material_groups, 2);
        assert!(s.shadows.draws >= 2, "the casters in the cascades: {s:?}");
        assert_eq!(s.shadows.instances % 3, 0, "all three, in each cascade");
        // Counted afresh each frame.
        let again = frame(&mut renderer, &mut target, &view, &cubes);
        assert_eq!(again.main, s.main);
        // Nothing changed: no object's record written again; one moved: its own.
        assert_eq!(again.objects_written, 0, "{again:?}");
        cubes[1].model = Mat4::from_translation(Vec3::new(0.0, 0.5, -2.0));
        let moved = frame(&mut renderer, &mut target, &view, &cubes);
        assert_eq!(moved.objects_written, 1, "{moved:?}");
        // Two realtime probes captured every frame (each face a view of its own, seeing none
        // of the cubes): the cubes keep their records from one frame to the next.
        for n in 1..5 {
            view.probes = (0..2)
                .map(|i| Probe {
                    image: None,
                    realtime: Some(n),
                    blend: 1.0,
                    key: format!("realtime:{i}"),
                    center: Vec3::new(0.0, 0.0, -2.0),
                    half_size: Vec3::splat(5.0),
                    box_projection: false,
                    importance: 1.0,
                    intensity: 1.0,
                    culling_mask: 0,
                })
                .collect();
            let s = frame(&mut renderer, &mut target, &view, &cubes);
            if n > 2 {
                assert_eq!(s.objects_written, 0, "frame {n}: {s:?}");
            }
        }
    }

    /// Draws sent as multi-draws (arguments in buffers) draw what one draw at a time does,
    /// shadows included, with fewer calls.
    #[test]
    fn multi_draws_draw_what_single_draws_do() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let (mut view, items) = red_cube_view();
        view.lights[0].shadow = Some(LightShadow {
            contact: 0.0,
            filter: ShadowFilter::Hard,
            strength: 1.0,
            bias: 0.05,
            normal_bias: 0.4,
            size: 0.0,
        });
        let blue = Arc::new(Material {
            key: "blue".into(),
            base_color: [0.0, 0.0, 1.0, 1.0],
            ..Default::default()
        });
        let sphere = umbara_assets::mesh::builtin("sphere").unwrap_or(items[0].mesh.clone());
        let mut scene: Vec<DrawItem> = Vec::new();
        for i in 0..8u32 {
            let mut c = items[0].clone();
            c.id = 10 + i;
            c.model = Mat4::from_translation(Vec3::new(i as f32 * 0.4 - 1.4, 0.0, -2.5))
                * Mat4::from_scale(Vec3::splat(0.15));
            // Two meshes, two materials, side by side in the lists.
            if i % 2 == 1 {
                c.mesh = sphere.clone();
                c.mesh_key = "sphere".into();
            }
            if i >= 4 {
                c.material = blue.clone();
            }
            scene.push(c);
        }
        let mut ground = items[0].clone();
        ground.id = 99;
        ground.model = Mat4::from_translation(Vec3::new(0.0, -0.4, -2.5))
            * Mat4::from_scale(Vec3::new(3.0, 0.05, 3.0));
        scene.push(ground);
        let shot = |multi: bool| {
            let mut renderer = Renderer::new(&device, &queue);
            if !renderer.multi_draw && multi {
                return None;
            }
            renderer.multi_draw = multi;
            // (Culled on the GPU, the draws are counted apart.)
            renderer.gpu_culling = false;
            let mut target = Target::new(&device, [64, 64]);
            renderer.begin_timing(&mut target);
            renderer.render(&mut target, &view, &scene);
            renderer.end_timing(&mut target);
            let img = renderer.read_pixels(&target)?;
            Some((img.rgba, target.draw_stats()))
        };
        let Some((single, s)) = shot(false) else {
            unreachable!("readback works")
        };
        assert_eq!(s.main.calls, s.main.draws);
        let Some((multi, m)) = shot(true) else {
            return;
        };
        assert!(single == multi, "the same image");
        assert_eq!(
            (m.main.draws, m.shadows.draws),
            (s.main.draws, s.shadows.draws)
        );
        assert!(m.main.calls < m.main.draws, "{m:?}");
        assert!(m.shadows.calls < m.shadows.draws, "{m:?}");
    }

    /// Prewarming compiles what a scene's first frame would: that frame makes no pipeline.
    #[test]
    fn prewarmed_pipelines_are_ready_for_the_first_frame() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (view, mut items) = red_cube_view();
        let mut glass = items[0].clone();
        glass.material = Arc::new(Material {
            key: "glass".into(),
            surface: Surface::Transparent,
            double_sided: true,
            ..Default::default()
        });
        items.push(glass);
        let before = renderer.pipeline_count();
        renderer.prewarm(&view, &items);
        let warmed = renderer.pipeline_count();
        assert!(warmed > before, "{before} → {warmed}");
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.pipeline_count(), warmed, "nothing left to make");
    }

    /// Prewarmed as the frame picks its passes: reflections on in the settings but at
    /// nothing in the camera's post (none written), and a surface that scatters (every opaque
    /// material drawn with subsurface while it's in view, and without it once it's out).
    #[test]
    fn prewarm_makes_the_passes_the_frame_draws_with() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        if renderer.samples != 1 {
            return;
        }
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        view.quality.ssr = true;
        view.post.ssr_intensity = 0.0;
        view.quality.subsurface = true;
        let mut skin = items[0].clone();
        skin.material = Arc::new(Material {
            key: "skin".into(),
            subsurface: Some(Subsurface {
                color: [1.0, 0.3, 0.2],
                spread: 0.5,
                thickness: 0.5,
            }),
            ..Default::default()
        });
        skin.model = Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0));
        assert!(skin.material.scatters());
        items.push(skin);
        renderer.prewarm(&view, &items);
        let warmed = renderer.pipeline_count();
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.pipeline_count(), warmed, "with the skin in view");
        renderer.render(&mut target, &view, &items[..1]);
        assert_eq!(renderer.pipeline_count(), warmed, "with it out of view");
    }

    /// Culled on the GPU: a cube behind a wall isn't drawn (its draw has no instance in
    /// either phase), and the picture is what drawing everything gives; the same frame again
    /// culls the same; with the wall gone, the cube is drawn in that very frame (phase B finds
    /// it), not after.
    #[test]
    fn gpu_culling_hides_what_is_behind_and_shows_it_at_once() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        if !renderer.gpu_culling || !renderer.multi_draw {
            return;
        }
        let mut target = Target::new(&device, [64, 64]);
        let (view, items) = red_cube_view();
        let mut wall = items[0].clone();
        wall.id = 8;
        wall.material = Arc::new(Material {
            key: "grey".into(),
            base_color: [0.5, 0.5, 0.5, 1.0],
            ..Default::default()
        });
        wall.model = Mat4::from_translation(Vec3::new(0.0, 0.0, 1.5))
            * Mat4::from_scale(Vec3::new(6.0, 6.0, 0.2));
        let with_wall = vec![items[0].clone(), wall];
        // Each draw's instances in phase A and in phase B.
        let drawn = |target: &Target| -> Vec<(u32, u32)> {
            let Some(tv) = target.views[0].as_ref() else {
                return Vec::new();
            };
            let n = u64::from(tv.cull.count);
            let read = |phase: usize| -> Vec<u32> {
                let Some(a) = &tv.cull.args[phase] else {
                    return Vec::new();
                };
                let bytes = crate::tests::read_buffer(&device, &queue, a, 0, n * 20);
                bytemuck::cast_slice::<u8, u32>(&bytes).to_vec()
            };
            let (a, b) = (read(0), read(1));
            (0..n as usize)
                .map(|r| (a[r * 5 + 1], b[r * 5 + 1]))
                .collect()
        };
        let center = |renderer: &Renderer, target: &Target| -> Vec<u8> {
            let Some(img) = renderer.read_pixels(target) else {
                unreachable!("readback works")
            };
            let i = (32 * 64 + 32) * 4;
            img.rgba[i..i + 3].to_vec()
        };
        for _ in 0..3 {
            renderer.render(&mut target, &view, &with_wall);
        }
        let hidden = drawn(&target);
        assert_eq!(hidden.len(), 2, "two draws");
        let total: u32 = hidden.iter().map(|d| d.0 + d.1).sum();
        assert_eq!(total, 1, "only the wall: {hidden:?}");
        let culled = renderer.read_pixels(&target).map(|i| i.rgba);
        // Counted for the stats once the frame's counts come back.
        for _ in 0..10 {
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            renderer.render(&mut target, &view, &with_wall);
            if renderer.occluded == 1 {
                break;
            }
        }
        assert_eq!(renderer.occluded, 1, "the cube counted as culled");
        renderer.render(&mut target, &view, &with_wall);
        assert_eq!(drawn(&target), hidden, "the same frame culls the same");
        // Everything drawn: the same picture.
        let mut all = Renderer::new(&device, &queue);
        let mut all_target = Target::new(&device, [64, 64]);
        let mut plain = view.clone();
        plain.quality.occlusion_culling = false;
        for _ in 0..4 {
            all.render(&mut all_target, &plain, &with_wall);
        }
        assert!(
            all.read_pixels(&all_target).map(|i| i.rgba) == culled,
            "the picture culling leaves"
        );
        // The wall gone: the cube drawn in this frame, by phase B.
        renderer.render(&mut target, &view, &items);
        let px = center(&renderer, &target);
        assert!(px[0] > 100 && px[1] < 60, "the red cube at once: {px:?}");
        assert_eq!(drawn(&target), vec![(0, 1)]);
        // And seen since: drawn in phase A.
        renderer.render(&mut target, &view, &items);
        assert_eq!(drawn(&target), vec![(1, 0)]);
    }

    /// A big mesh drawn in meshlets by the GPU's culling: those out of view or facing away
    /// are left out (of an instance mirrored too: its own way), and the picture is the one
    /// drawing it whole makes.
    #[test]
    fn meshlets_out_of_view_or_facing_away_are_left_out() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        if !renderer.gpu_culling || !renderer.multi_draw {
            return;
        }
        // (Small for meshlets, but drawn in them here.)
        renderer.meshlet_triangles = 0;
        let (view, items) = red_cube_view();
        let (rings, segments) = (48u32, 64u32);
        let mut positions = Vec::new();
        for r in 0..=rings {
            let t = std::f32::consts::PI * r as f32 / rings as f32;
            for s in 0..=segments {
                let p = std::f32::consts::TAU * s as f32 / segments as f32;
                positions.push([t.sin() * p.cos(), t.cos(), t.sin() * p.sin()]);
            }
        }
        let w = segments + 1;
        let mut indices = Vec::new();
        for r in 0..rings {
            for s in 0..segments {
                let i = r * w + s;
                indices.extend([i, i + 1, i + w + 1, i, i + w + 1, i + w]);
            }
        }
        let mut ball = umbara_assets::MeshData::new(positions, None, None, indices);
        ball.optimize_triangles();
        assert!(!ball.meshlets.is_empty());
        let ball = Arc::new(ball);
        // Half out of view on the right, and a mirrored one on the left.
        let mut right = items[0].clone();
        right.mesh_key = "test:ball".into();
        right.mesh = ball.clone();
        right.id = 5;
        right.model = Mat4::from_translation(Vec3::new(1.3, 0.0, 0.0));
        right.prev_model = right.model;
        let mut left = right.clone();
        left.id = 6;
        left.model = Mat4::from_translation(Vec3::new(-1.3, 0.0, 0.0))
            * Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        left.prev_model = left.model;
        let balls = vec![right, left];
        let mut target = Target::new(&device, [64, 64]);
        for _ in 0..3 {
            renderer.render(&mut target, &view, &balls);
        }
        let culled = renderer.read_pixels(&target).map(|i| i.rgba);
        for _ in 0..10 {
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            renderer.render(&mut target, &view, &balls);
            if target.views[0]
                .as_ref()
                .is_some_and(|v| v.cull.meshlets_tested > 0)
            {
                break;
            }
        }
        let Some(cull) = target.views[0].as_ref().map(|v| &v.cull) else {
            unreachable!()
        };
        let each = ball.meshlets.len() as u32;
        // Both phases' meshlets: the instances in A (seen) and none in B.
        assert_eq!(cull.meshlets_tested, 2 * each);
        // (Of the mirrored one, only those out of view: its cones aren't used.)
        assert!(
            cull.meshlets_hidden > each / 4 && cull.meshlets_hidden < each,
            "some left out (behind, or out of view), not all: {} of {}",
            cull.meshlets_hidden,
            2 * each
        );
        // Drawn whole: the same picture.
        let mut all = Renderer::new(&device, &queue);
        let mut all_target = Target::new(&device, [64, 64]);
        let mut plain = view.clone();
        plain.quality.occlusion_culling = false;
        for _ in 0..3 {
            all.render(&mut all_target, &plain, &balls);
        }
        let whole = all.read_pixels(&all_target).map(|i| i.rgba);
        assert!(whole == culled, "the picture meshlets leave");
        // (It shows: red at the right ball's near side.)
        let Some(img) = whole else { unreachable!() };
        let i = (32 * 64 + 50) * 4;
        assert!(img[i] > 60, "{:?}", &img[i..i + 4]);
        // With fewer triangles than meshlets are drawn with: drawn whole.
        let mut fewer = Renderer::new(&device, &queue);
        fewer.meshlet_triangles = ball.indices.len() as u32 / 3 + 1;
        let mut fewer_target = Target::new(&device, [64, 64]);
        fewer.render(&mut fewer_target, &view, &balls);
        assert_eq!(
            fewer_target.views[0].as_ref().map(|v| v.cull.meshlets),
            Some(0)
        );
    }

    /// A big ball's shadow, its meshlets culled on the GPU against each cascade (out of its
    /// sides, or facing away from the sun): the picture drawing it whole into them makes.
    #[test]
    fn shadow_cascades_draw_big_casters_in_meshlets() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut culled = Renderer::new(&device, &queue);
        if !culled.gpu_culling || !culled.multi_draw {
            return;
        }
        culled.meshlet_triangles = 0;
        let mut whole = Renderer::new(&device, &queue);
        whole.gpu_culling = false;
        let (mut view, items) = red_cube_view();
        view.lights[0].direction = Vec3::new(0.4, -1.0, -0.3).normalize();
        view.lights[0].shadow = Some(LightShadow {
            contact: 0.0,
            filter: ShadowFilter::Hard,
            strength: 1.0,
            bias: 0.02,
            normal_bias: 0.2,
            size: 0.1,
        });
        let mut ball = umbara_assets::mesh::builtin("sphere")
            .map(|m| (*m).clone())
            .unwrap_or_default();
        // (Made finer: big enough for meshlets.)
        while ball.indices.len() / 3 < umbara_assets::mesh::MESHLET_MIN_TRIANGLES * 4 {
            ball = subdivided(&ball);
        }
        ball.optimize_triangles();
        assert!(!ball.meshlets.is_empty());
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut ground = items[0].clone();
        ground.id = 3;
        ground.mesh = plane;
        ground.mesh_key = "builtin:plane".into();
        ground.model =
            Mat4::from_translation(Vec3::new(0.0, -1.2, 0.0)) * Mat4::from_scale(Vec3::splat(20.0));
        ground.prev_model = ground.model;
        let mut balls = vec![ground];
        let ball = Arc::new(ball);
        for (k, x) in [-0.9f32, 0.9].into_iter().enumerate() {
            let mut b = items[0].clone();
            b.id = 10 + k as u32;
            b.mesh = ball.clone();
            b.mesh_key = "test:fine ball".into();
            b.model = Mat4::from_translation(Vec3::new(x, -0.4, -0.5))
                * Mat4::from_scale(Vec3::splat(0.6));
            b.prev_model = b.model;
            balls.push(b);
        }
        let picture = |r: &mut Renderer| {
            let mut target = Target::new(&device, [64, 64]);
            for _ in 0..3 {
                r.render(&mut target, &view, &balls);
            }
            let img = r.read_pixels(&target).map(|i| i.rgba);
            (target, img)
        };
        let (mut target, a) = picture(&mut culled);
        let (_, b) = picture(&mut whole);
        assert!(a == b, "the picture drawing them whole makes");
        // Shadowed ground (the light's way blocked): darker than lit ground.
        let Some(img) = b else { unreachable!() };
        let lum = |x: usize, y: usize| u32::from(img[(y * 64 + x) * 4 + 1]);
        assert!(lum(2, 62) > 0 || lum(62, 62) > 0, "the ground is lit");
        for _ in 0..10 {
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            culled.render(&mut target, &view, &balls);
            if target.views[0]
                .as_ref()
                .is_some_and(|v| v.shadow_cull.iter().any(|c| c.meshlets_tested > 0))
            {
                break;
            }
        }
        let Some(vt) = target.views[0].as_ref() else {
            unreachable!()
        };
        let tested: u32 = vt.shadow_cull.iter().map(|c| c.meshlets_tested).sum();
        let hidden: u32 = vt.shadow_cull.iter().map(|c| c.meshlets_hidden).sum();
        assert!(
            tested > 0 && hidden > 0 && hidden < tested,
            "{hidden} of {tested}"
        );
    }

    /// `m` with each triangle split in four (its vertices' midpoints pushed to the unit
    /// sphere: a finer ball).
    fn subdivided(m: &umbara_assets::MeshData) -> umbara_assets::MeshData {
        let mut positions = m.positions.clone();
        let mut mid = std::collections::HashMap::new();
        let mut at = |a: u32, b: u32, positions: &mut Vec<[f32; 3]>| -> u32 {
            *mid.entry((a.min(b), a.max(b))).or_insert_with(|| {
                let p = (Vec3::from(positions[a as usize]) + Vec3::from(positions[b as usize]))
                    .normalize()
                    * Vec3::from(positions[a as usize]).length();
                positions.push(p.to_array());
                positions.len() as u32 - 1
            })
        };
        let mut indices = Vec::new();
        for t in m.indices.chunks(3) {
            let (a, b, c) = (t[0], t[1], t[2]);
            let ab = at(a, b, &mut positions);
            let bc = at(b, c, &mut positions);
            let ca = at(c, a, &mut positions);
            indices.extend([a, ab, ca, ab, b, bc, ca, bc, c, ab, bc, ca]);
        }
        umbara_assets::MeshData::new(positions, None, None, indices)
    }

    /// A wall in front of the cube: after the queries come back the cube isn't drawn; with
    /// the wall gone, it is again (a frame or two later).
    #[test]
    fn hidden_objects_are_left_out_until_they_show() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        // (Tested on the GPU and read back: culling on the GPU is tested apart.)
        renderer.gpu_culling = false;
        let mut target = Target::new(&device, [64, 64]);
        let (view, items) = red_cube_view();
        let mut wall = items[0].clone();
        wall.id = 8;
        wall.material = Arc::new(Material {
            key: "grey".into(),
            base_color: [0.5, 0.5, 0.5, 1.0],
            ..Default::default()
        });
        wall.model = Mat4::from_translation(Vec3::new(0.0, 0.0, 1.5))
            * Mat4::from_scale(Vec3::new(6.0, 6.0, 0.2));
        let with_wall = vec![items[0].clone(), wall];
        let frames =
            |renderer: &mut Renderer, target: &mut Target, items: &[DrawItem], want: usize| {
                for _ in 0..20 {
                    renderer.render(target, &view, items);
                    let _ = device.poll(wgpu::PollType::Wait {
                        submission_index: None,
                        timeout: Some(std::time::Duration::from_secs(5)),
                    });
                    if renderer.occluded == want {
                        return true;
                    }
                }
                false
            };
        assert!(
            frames(&mut renderer, &mut target, &with_wall, 1),
            "the cube is culled behind the wall"
        );
        // It leaves the view, then comes back with nothing hiding it: drawn on the first
        // frame, not after its (stale) hidden result.
        let mut away = with_wall.clone();
        away[0].model = Mat4::from_translation(Vec3::new(50.0, 0.0, 0.0));
        renderer.render(&mut target, &view, &away);
        renderer.render(&mut target, &view, &items);
        assert_eq!(renderer.occluded, 0, "no pop-in");
        assert!(
            frames(&mut renderer, &mut target, &with_wall, 1),
            "culled behind the wall again"
        );
        assert!(
            frames(&mut renderer, &mut target, &items, 0),
            "drawn again once nothing hides it"
        );
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let i = (32 * 64 + 32) * 4;
        assert!(
            img.rgba[i] > 100 && img.rgba[i + 1] < 60,
            "{:?}",
            &img.rgba[i..i + 3]
        );
    }

    /// Out of focus, the cube's edge spreads onto the background; moving, it smears along
    /// its motion.
    #[test]
    fn depth_of_field_and_motion_blur_spread_the_cube() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [256, 256]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        let mut red_at = |view: &View, items: &[DrawItem], x: usize| {
            for _ in 0..2 {
                renderer.render(&mut target, view, items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            u32::from(img.rgba[(128 * 256 + x) * 4])
        };
        // Just left of the cube's left edge: the background, black.
        let x = (0..128)
            .rev()
            .find(|&x| red_at(&view, &items, x) < 4)
            .unwrap_or(0)
            .saturating_sub(2);
        let sharp = red_at(&view, &items, x);
        view.post.dof_focus_distance = 20.0;
        view.post.dof_focus_range = 1.0;
        view.post.dof_radius = 48.0;
        view.post.dof_near_radius = 48.0;
        let blurred = red_at(&view, &items, x);
        assert!(blurred > sharp + 10, "out of focus: {sharp} → {blurred}");
        // In focus: sharp again.
        view.post.dof_focus_distance = 3.0;
        let focused = red_at(&view, &items, x);
        assert!(
            focused < sharp + 6,
            "in focus: {sharp} → {focused} (blurred {blurred})"
        );
        // Moving a lot this frame: smeared over the background beside it.
        view.post.dof_radius = 0.0;
        view.post.dof_near_radius = 0.0;
        view.post.motion_blur = 1.0;
        items[0].prev_model = Mat4::from_translation(Vec3::new(0.6, 0.0, 0.0));
        let still = red_at(&view, &items, x);
        assert!(still > sharp + 10, "smeared: {sharp} → {still}");
    }

    /// Contrast adaptive sharpening crisps a soft edge (where it rounds into the face, brighter)
    /// and leaves flat colour as it was, with or without FXAA before it.
    #[test]
    fn contact_shadows_darken_where_things_touch() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let (mut view, items) = red_cube_view();
        // From above and in front, a box on a floor; the sun low from the side.
        let eye = Vec3::new(0.0, 2.0, 3.5);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        view.eye = eye;
        view.quality.shadow_resolution = 512;
        let sun = &mut view.lights[0];
        sun.direction = Vec3::new(-1.0, -0.6, -0.2).normalize();
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(8.0, 0.1, 8.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 8;
        let items = vec![items[0].clone(), floor];
        let mut shade = |contact: f32| -> Vec<u8> {
            view.lights[0].shadow = Some(LightShadow {
                filter: ShadowFilter::Soft,
                strength: 1.0,
                bias: 0.02,
                normal_bias: 0.02,
                size: 0.0,
                contact,
            });
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let without = shade(0.0);
        let with = shade(0.6);
        let (mut darker, mut brighter) = (0, 0);
        for (a, b) in without.iter().zip(&with).step_by(4) {
            if *b + 8 < *a {
                darker += 1;
            } else if *b > *a + 8 {
                brighter += 1;
            }
        }
        // Where the box meets the floor: a little beyond what the shadow map catches.
        assert!(darker > 8, "contact shadows show: {darker} pixels darker");
        assert_eq!(brighter, 0, "and never lighten");
        // Off again: as before.
        assert_eq!(shade(0.0), without);
    }

    /// Glass doesn't take the ambient occlusion of what's behind it: with AO on, a pane (as
    /// opaque as its alpha 1 makes it, matte) in front of a box on a floor looks the same as
    /// in front of the floor alone (the box's AO is behind it, hidden).
    #[test]
    fn transparent_surfaces_dont_take_the_ao_behind_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [96, 96]);
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 1.2, 3.0);
        let at = Vec3::new(0.0, -0.4, 0.0);
        view.view = glam::camera::rh::view::look_at_mat4(eye, at, Vec3::Y);
        view.eye = eye;
        view.post.ao_intensity = 1.0;
        // Ambient light everywhere (what AO darkens), and no sun to wash it out.
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(1.0);
        view.environment.ambient_intensity = 2.0;
        view.lights.clear();
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(8.0, 0.1, 8.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 8;
        let mut pane = items[0].clone();
        pane.material = Arc::new(Material {
            // Its own (materials are kept on the GPU by their key).
            key: "test glass".into(),
            surface: Surface::Transparent,
            base_color: [0.8, 0.8, 0.8, 1.0],
            smoothness: 0.0,
            metallic: 0.0,
            reflections: false,
            specular_highlights: false,
            ..(*items[0].material).clone()
        });
        // Across the camera's view, close: all it sees.
        let dir = (at - eye).normalize();
        pane.model = Mat4::from_scale_rotation_translation(
            Vec3::new(4.0, 4.0, 0.02),
            glam::Quat::from_rotation_arc(Vec3::Z, -dir),
            eye + dir * 0.6,
        );
        pane.id = 9;
        let mut shade = |ao: AmbientOcclusion, items: &[DrawItem]| -> Vec<u8> {
            view.quality.ambient_occlusion = ao;
            renderer.render(&mut target, &view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let scene = [items[0].clone(), floor.clone(), pane.clone()];
        let empty = [floor, pane];
        // What the box does to the picture (what shows of it through the pane), with AO off
        // and on: AO adds nothing to it over the pane.
        let off = (
            shade(AmbientOcclusion::Off, &scene),
            shade(AmbientOcclusion::Off, &empty),
        );
        let on = (
            shade(AmbientOcclusion::Gtao, &scene),
            shade(AmbientOcclusion::Gtao, &empty),
        );
        let differ = (0..off.0.len())
            .filter(|&i| i % 4 < 3)
            .filter(|&i| {
                let box_off = i32::from(off.0[i]) - i32::from(off.1[i]);
                let box_on = i32::from(on.0[i]) - i32::from(on.1[i]);
                (box_on - box_off).abs() > 3
            })
            .count();
        assert_eq!(
            differ, 0,
            "the box's AO shows on the pane in {differ} channels"
        );
    }

    /// The project's shadow softness widens soft shadows' edges (more pixels between lit and
    /// shadowed), and soft shadows off makes them hard.
    #[test]
    fn shadow_softness_widens_soft_edges() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 2.0, 3.5);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        view.eye = eye;
        view.quality.shadow_resolution = 512;
        view.lights[0].direction = Vec3::new(-1.0, -0.6, -0.2).normalize();
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(8.0, 0.1, 8.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 8;
        let items = vec![items[0].clone(), floor];
        let mut shade = |soft: bool, softness: f32| -> Vec<u8> {
            view.quality.soft_shadows = soft;
            view.quality.shadow_softness = softness;
            view.lights[0].shadow = Some(LightShadow {
                filter: ShadowFilter::Soft,
                strength: 1.0,
                bias: 0.02,
                normal_bias: 0.02,
                size: 0.0,
                contact: 0.0,
            });
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let differ = |a: &[u8], b: &[u8]| {
            a.iter()
                .zip(b)
                .step_by(4)
                .filter(|(x, y)| x.abs_diff(**y) > 6)
                .count()
        };
        let hard = shade(false, 1.0);
        let soft = shade(true, 1.0);
        let softer = shade(true, 3.0);
        let edge = differ(&hard, &soft);
        let wide = differ(&hard, &softer);
        assert!(edge > 0, "soft edges aren't hard ones");
        assert!(wide > edge + 10, "wider: {edge} → {wide} pixels");
        assert_eq!(shade(false, 3.0), hard, "off, the softness doesn't matter");
    }

    /// A vertex function feels the view's wind where its object stands (`in.wind`): a cube
    /// blown by it moves with the wind everywhere, and away from a spherical wind's centre.
    #[test]
    fn vertex_functions_feel_the_wind() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let size = 128usize;
        let mut target = Target::new(&device, [size as u32, size as u32]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        let source = "shader \"Test/Blown\" { lighting: lit }
fn vertex(in: VertexInput) -> Vertex {
    var v = vertex_of(in);
    v.position = v.position + (in.to_object * vec4<f32>(in.wind.xyz, 0.0)).xyz * 0.5;
    return v;
}
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    s.albedo = vec3<f32>(1.0, 0.0, 0.0);
    return s;
}
";
        let mut cube = items[0].clone();
        cube.material = custom_material("blown", source, Surface::Opaque);
        let items = vec![cube];
        // The red pixels' mean column (in pixels from the left).
        let mut centre = |wind: Wind| -> f32 {
            view.wind = wind;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let (mut sum, mut n) = (0.0f32, 0.0f32);
            for (i, p) in img.rgba.chunks(4).enumerate() {
                if p[0] > 40 && u32::from(p[0]) > u32::from(p[1]) + 30 {
                    sum += (i % size) as f32;
                    n += 1.0;
                }
            }
            assert!(n > 100.0, "the cube is seen: {n} pixels");
            sum / n
        };
        let still = centre(Wind::default());
        let blown = centre(Wind {
            direction: Vec3::new(1.0, 0.0, 0.0),
            turbulence: 1.0,
            spheres: Vec::new(),
        });
        let pushed = centre(Wind {
            spheres: vec![WindSphere {
                position: Vec3::new(1.0, 0.0, 0.0),
                radius: 2.0,
                strength: 2.0,
                turbulence: 0.0,
            }],
            ..Wind::default()
        });
        let beyond = centre(Wind {
            spheres: vec![WindSphere {
                position: Vec3::new(5.0, 0.0, 0.0),
                radius: 2.0,
                strength: 2.0,
                turbulence: 0.0,
            }],
            ..Wind::default()
        });
        assert!((still - size as f32 / 2.0).abs() < 2.0, "still: {still}");
        assert!(blown > still + 8.0, "blown along +X: {still} -> {blown}");
        assert!(
            pushed < still - 8.0,
            "pushed from the right: {still} -> {pushed}"
        );
        assert!(
            (beyond - still).abs() < 0.5,
            "out of reach: {still} -> {beyond}"
        );
    }

    /// The Vegetation shader sways with the wind zones where they blow, its own wind where
    /// none do, and its own always when told not to follow them.
    #[test]
    fn vegetation_sways_with_the_wind_zones() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let Some((_, _, source)) = umbara_assets::shader::BUILTIN_SHADERS
            .iter()
            .find(|(r, _, _)| *r == "builtin:vegetation")
        else {
            unreachable!()
        };
        let mut renderer = Renderer::new(&device, &queue);
        let size = 128usize;
        let mut target = Target::new(&device, [size as u32, size as u32]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        let tuned = source
            .replace("height: Float = 5", "height: Float = 0.5")
            .replace(
                "wind_strength: Range(0, 2) = 0.15",
                "wind_strength: Range(0, 2) = 1",
            )
            .replace("flutter: Range(0, 1) = 0.3", "flutter: Range(0, 1) = 0");
        let plant = |key: &str, follow: bool| {
            let src = if follow {
                tuned.clone()
            } else {
                tuned.replace("wind_zones: Toggle = true", "wind_zones: Toggle = false")
            };
            let mut cube = items[0].clone();
            cube.material = custom_material(key, &src, Surface::Cutout);
            vec![cube]
        };
        let (follows, own) = (plant("follows", true), plant("own", false));
        // The lit pixels' mean column.
        let mut centre = |items: &[DrawItem], wind: Wind| -> f32 {
            view.wind = wind;
            renderer.render(&mut target, &view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let (mut sum, mut n) = (0.0f32, 0.0f32);
            for (i, p) in img.rgba.chunks(4).enumerate() {
                if p[1] > 30 {
                    sum += (i % size) as f32;
                    n += 1.0;
                }
            }
            assert!(n > 100.0, "the plant is seen: {n} pixels");
            sum / n
        };
        let westerly = Wind {
            direction: Vec3::new(-1.0, 0.0, 0.0),
            ..Wind::default()
        };
        let calm = centre(&follows, Wind::default());
        let blown = centre(&follows, westerly.clone());
        let ignoring = centre(&own, westerly);
        // Its own wind blows towards +X.
        assert!(calm > size as f32 / 2.0 + 2.0, "its own wind: {calm}");
        assert!(blown < size as f32 / 2.0 - 4.0, "the zones' wind: {blown}");
        assert!(
            (ignoring - calm).abs() < 0.5,
            "not following: {calm} vs {ignoring}"
        );
    }

    /// In the shadow passes a vertex function knows it (`in.shadow`) and `in.eye` is the
    /// light: a caster flattened across the way to the light (a card turned to it, as an
    /// impostor's is) casts on the floor the shadow it cast whole; one taken out of the
    /// shadow pass casts none.
    #[test]
    fn shadow_passes_see_from_the_light() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 2.0, 3.5);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        view.eye = eye;
        view.quality.shadow_resolution = 512;
        view.quality.soft_shadows = false;
        view.lights[0].direction = Vec3::new(-1.0, -0.6, -0.2).normalize();
        view.lights[0].shadow = Some(LightShadow {
            filter: ShadowFilter::Hard,
            strength: 1.0,
            bias: 0.02,
            normal_bias: 0.02,
            size: 0.0,
            contact: 0.0,
        });
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(8.0, 0.1, 8.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 8;
        let caster = |key: &str, in_shadow: &str| {
            let source = format!(
                "shader \"Test/{key}\" {{ lighting: lit }}
fn vertex(in: VertexInput) -> Vertex {{
    var v = vertex_of(in);
    let d = normalize(in.eye);
    if (in.shadow) {{ {in_shadow} }}
    return v;
}}
fn surface(in: SurfaceInput) -> Surface {{ return default_surface(); }}
"
            );
            let mut cube = items[0].clone();
            cube.material = custom_material(key, &source, Surface::Opaque);
            cube
        };
        let mut shade = |items: &[DrawItem]| -> Vec<u8> {
            renderer.render(&mut target, &view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let whole = shade(&[caster("whole", ""), floor.clone()]);
        let flat = shade(&[
            caster("flat", "v.position = v.position - d * dot(v.position, d);"),
            floor.clone(),
        ]);
        let gone = shade(&[
            caster("gone", "v.position = vec3<f32>(0.0);"),
            floor.clone(),
        ]);
        let bare = shade(&[floor]);
        // The floor's pixels: where the cube, casting nothing, doesn't change the picture.
        let floor_px: Vec<usize> = (0..bare.len() / 4)
            .filter(|&i| (0..3).all(|c| gone[i * 4 + c].abs_diff(bare[i * 4 + c]) <= 2))
            .collect();
        let differ = |a: &[u8], b: &[u8]| {
            floor_px
                .iter()
                .filter(|&&i| (0..3).any(|c| a[i * 4 + c].abs_diff(b[i * 4 + c]) > 12))
                .count()
        };
        let shadow = differ(&whole, &gone);
        assert!(
            shadow > 200,
            "the cube's shadow on the floor: {shadow} pixels"
        );
        let off = differ(&whole, &flat);
        assert!(
            off * 20 < shadow,
            "flattened towards the light: {off} of {shadow} pixels"
        );
    }

    /// A flat floor seen at a grazing angle, the sun and a point light low over it: contact
    /// shadows darken none of it (nothing stands on it). Rays leaving the floor used to find
    /// the floor itself in front of them (the depth is coarse at grazing angles): bands and
    /// arcs of shadow over open ground.
    #[test]
    fn flat_floors_dont_shadow_themselves() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [160, 90]);
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 1.0, 6.0);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 0.2, -10.0), Vec3::Y);
        view.eye = eye;
        view.proj = glam::camera::rh::proj::directx::perspective(1.0, 16.0 / 9.0, 0.1, 200.0);
        view.quality.shadow_resolution = 512;
        // Each frame as the last (no jitter between them): only the contact shadows differ.
        view.quality.anti_aliasing = AntiAliasing::None;
        view.lights[0].direction = Vec3::new(1.0, -0.25, -0.3).normalize();
        view.lights[0].color = Vec3::splat(2.0);
        view.lights.push(Light {
            kind: LightKind::Point,
            position: Vec3::new(-1.6, -0.2, 0.4),
            direction: Vec3::NEG_Y,
            color: Vec3::splat(8.0),
            range: 8.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: None,
            layers: u8::MAX,
            cookie: None,
        });
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(60.0, 0.1, 60.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 8;
        let items = vec![floor];
        let shadow = |contact: f32| {
            Some(LightShadow {
                filter: ShadowFilter::Soft,
                strength: 1.0,
                bias: 0.02,
                normal_bias: 0.02,
                size: 0.0,
                contact,
            })
        };
        let mut shade = |contact: f32| -> Vec<u8> {
            view.lights[0].shadow = shadow(contact);
            view.lights[1].shadow = shadow(contact);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let without = shade(0.0);
        let with = shade(0.6);
        let darker = without
            .iter()
            .zip(&with)
            .step_by(4)
            .filter(|(x, y)| u32::from(**y) + 8 < u32::from(**x))
            .count();
        assert!(darker < 10, "{darker} pixels of open floor shadowed");
    }

    /// A view whose shadows and prepass are made into the GPU's commands on worker threads
    /// looks the same, to the byte, as one made all on this thread, frame after frame (the
    /// shadow atlas kept between them, ambient occlusion read from the prepass).
    #[test]
    fn views_made_apart_on_worker_threads_look_the_same() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(1.5, 2.0, 6.0);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        view.eye = eye;
        view.proj = glam::camera::rh::proj::directx::perspective(1.0, 16.0 / 9.0, 0.1, 200.0);
        view.quality.shadow_resolution = 512;
        view.quality.ambient_occlusion = AmbientOcclusion::Gtao;
        view.quality.anti_aliasing = AntiAliasing::None;
        let shadow = Some(LightShadow {
            filter: ShadowFilter::Soft,
            strength: 1.0,
            bias: 0.02,
            normal_bias: 0.02,
            size: 0.0,
            contact: 0.0,
        });
        view.lights[0].direction = Vec3::new(0.6, -1.0, -0.4).normalize();
        view.lights[0].shadow = shadow;
        view.lights.push(Light {
            kind: LightKind::Point,
            position: Vec3::new(-1.5, 1.5, 1.0),
            direction: Vec3::NEG_Y,
            color: Vec3::splat(6.0),
            range: 8.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow,
            layers: u8::MAX,
            cookie: None,
        });
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(20.0, 0.1, 20.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 1;
        let mut scene = vec![floor];
        for (i, x) in [-1.5f32, 0.0, 1.5].into_iter().enumerate() {
            let mut cube = items[0].clone();
            cube.model = Mat4::from_translation(Vec3::new(x, 0.0, -x * 0.5));
            cube.id = 2 + i as u32;
            scene.push(cube);
        }
        let frames = |apart: bool| -> Vec<Vec<u8>> {
            let mut renderer = Renderer::new(&device, &queue);
            renderer.encode_apart = apart;
            let mut target = Target::new(&device, [160, 90]);
            (0..3)
                .map(|_| {
                    renderer.render(&mut target, &view, &scene);
                    let Some(img) = renderer.read_pixels(&target) else {
                        unreachable!()
                    };
                    img.rgba
                })
                .collect()
        };
        let apart = frames(true);
        let together = frames(false);
        for (i, (a, b)) in apart.iter().zip(&together).enumerate() {
            let differ = a.iter().zip(b).filter(|(x, y)| x != y).count();
            assert_eq!(differ, 0, "frame {i}: {differ} bytes differ");
        }
        // Something was drawn, and shadowed: not all one colour.
        let first = &apart[0];
        assert!(first.chunks(4).any(|p| p != &first[..4]));
    }

    /// A point light and the sun each get contact shadows of their own (a channel each),
    /// and a light without them gets none.
    #[test]
    fn point_lights_get_contact_shadows_too() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 2.0, 3.5);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        view.eye = eye;
        view.quality.shadow_resolution = 512;
        // The sun low from the right, and a bright point light low at the box's left.
        view.lights[0].direction = Vec3::new(1.0, -0.6, -0.2).normalize();
        view.lights[0].color = Vec3::splat(2.0);
        view.lights.push(Light {
            kind: LightKind::Point,
            position: Vec3::new(-1.6, 0.9, 0.4),
            direction: Vec3::NEG_Y,
            color: Vec3::splat(8.0),
            range: 8.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: None,
            layers: u8::MAX,
            cookie: None,
        });
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(8.0, 0.1, 8.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 8;
        // A low plank on the floor: what shadow maps are too coarse for, contact shadows catch.
        let mut plank = items[0].clone();
        plank.model = Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 0.08, 1.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.46, 0.0),
        );
        let items = vec![plank, floor];
        let shadow = |contact: f32| {
            Some(LightShadow {
                filter: ShadowFilter::Soft,
                strength: 1.0,
                bias: 0.02,
                normal_bias: 0.02,
                size: 0.0,
                contact,
            })
        };
        let mut shade = |sun: f32, point: f32| -> Vec<u8> {
            view.lights[0].shadow = shadow(sun);
            view.lights[1].shadow = shadow(point);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let darker = |a: &[u8], b: &[u8]| {
            a.iter()
                .zip(b)
                .step_by(4)
                .filter(|(x, y)| u32::from(**y) + 8 < u32::from(**x))
                .count()
        };
        let none = shade(0.0, 0.0);
        let point = shade(0.0, 0.6);
        let both = shade(0.6, 0.6);
        assert!(
            darker(&none, &point) > 8,
            "the point light's: {}",
            darker(&none, &point)
        );
        assert!(darker(&point, &both) > 0, "and the sun's on top");
        assert_eq!(shade(0.0, 0.0), none, "off again: as before");
    }

    /// A lone shiny sphere can't reflect anything on screen (it's convex, nothing else is
    /// there): reflections on change none of its pixels. Its rays used to hit the surface
    /// they left, a speckle all over it.
    #[test]
    fn reflections_dont_speckle_a_lone_shiny_sphere() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let (mut view, items) = red_cube_view();
        view.environment.ambient_color = Vec3::splat(0.5);
        view.clear = Clear::Color(Vec3::new(0.2, 0.3, 0.6));
        let Some(sphere) = umbara_assets::mesh::builtin("sphere") else {
            unreachable!()
        };
        let mut ball = items[0].clone();
        ball.mesh_key = "builtin:sphere".into();
        ball.mesh = sphere;
        ball.model = Mat4::from_scale(Vec3::splat(2.0));
        ball.material = Arc::new(Material {
            key: "chrome".into(),
            base_color: [0.1, 0.6, 0.4, 1.0],
            metallic: 0.6,
            smoothness: 0.85,
            ..Default::default()
        });
        let items = vec![ball];
        let mut shade = |ssr: bool| -> Vec<u8> {
            view.quality.ssr = ssr;
            view.post.ssr_intensity = if ssr { 1.0 } else { 0.0 };
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let without = shade(false);
        let with = shade(true);
        let changed = without
            .chunks(4)
            .zip(with.chunks(4))
            .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 6))
            .count();
        assert!(changed < 20, "{changed} pixels speckled");
    }

    /// A red cube on a shiny floor: the floor reflects it; rough, the reflection blurs when
    /// asked (its edges softer), and the surfaces rougher than the most reflect nothing.
    #[test]
    fn rough_reflections_blur_and_the_roughest_reflect_nothing() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let size = 192usize;
        let mut target = Target::new(&device, [size as u32, size as u32]);
        let (cube_view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 1.0, 4.0);
        let mut view = View::new(
            glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 0.2, 0.0), Vec3::Y),
            cube_view.proj,
            false,
            0.1,
            100.0,
        );
        view.clear = Clear::Color(Vec3::new(0.05, 0.05, 0.08));
        view.lights = cube_view.lights.clone();
        view.lights[0].direction = Vec3::new(0.3, -1.0, -0.5).normalize();
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.05);
        view.quality.bloom = false;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ssr = true;
        let mut cube = items[0].clone();
        cube.model = Mat4::from_translation(Vec3::new(0.0, 0.5, 0.0));
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(20.0));
        floor.id = 8;
        floor.material = Arc::new(Material {
            key: "floor".into(),
            base_color: [0.6, 0.6, 0.6, 1.0],
            metallic: 1.0,
            smoothness: 0.6,
            ..Default::default()
        });
        let items = vec![cube, floor];
        let mut shade = |intensity: f32, blur: f32, max_roughness: f32| -> Vec<u8> {
            view.post.ssr_intensity = intensity;
            view.post.ssr_blur = blur;
            view.post.ssr_max_roughness = max_roughness;
            view.post.ssr_distance = 6.0;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        // The floor below the cube, where it's reflected: how much red, and how sharp
        // (red's change from pixel to pixel along the rows).
        let measure = |img: &[u8]| {
            let (mut red, mut edges) = (0u32, 0u32);
            for y in size * 3 / 4..size {
                for x in size / 4..size * 3 / 4 {
                    let i = (y * size + x) * 4;
                    red += u32::from(img[i]).saturating_sub(u32::from(img[i + 1]));
                    edges += u32::from(img[i].abs_diff(img[i + 4]));
                }
            }
            (red, edges)
        };
        let (plain, _) = measure(&shade(0.0, 0.0, 0.5));
        let (sharp_red, sharp_edges) = measure(&shade(1.0, 0.0, 0.5));
        let (blur_red, blur_edges) = measure(&shade(1.0, 1.0, 0.5));
        assert!(sharp_red > plain + 500, "reflected: {plain} -> {sharp_red}");
        assert!(
            blur_red > plain + 500,
            "still reflected blurred: {plain} -> {blur_red}"
        );
        assert!(
            blur_edges * 10 < sharp_edges * 9,
            "softer: {sharp_edges} -> {blur_edges}"
        );
        // Rougher than the most: the environment's reflection only.
        let (rough_red, _) = measure(&shade(1.0, 0.0, 0.3));
        assert!(rough_red < plain + 100, "{plain} -> {rough_red}");
    }

    /// Traced reflections light what they find by a few of the lights, each chosen by how
    /// much it gives: over frames, as much as all of them. Eight point lights an eighth as
    /// strong reflect as one does.
    #[test]
    fn traced_reflections_add_up_many_lights() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        renderer.build_rays_at_once(true);
        let size = 96usize;
        let mut target = Target::new(&device, [size as u32, size as u32]);
        let (cube_view, items) = red_cube_view();
        let mut view = View::new(
            glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 3.0, 3.0), Vec3::ZERO, Vec3::Y),
            cube_view.proj,
            false,
            0.1,
            100.0,
        );
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ssr = true;
        view.quality.ray_tracing = true;
        view.post.ssr_ray_traced = true;
        view.post.ssr_intensity = 1.0;
        view.post.ssr_distance = 20.0;
        let mut cube = items[0].clone();
        cube.model =
            Mat4::from_translation(Vec3::new(0.0, 3.0, -3.0)) * Mat4::from_scale(Vec3::splat(2.0));
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(20.0));
        floor.id = 8;
        floor.material = Arc::new(Material {
            key: "mirror".into(),
            base_color: [0.9, 0.9, 0.9, 1.0],
            metallic: 1.0,
            smoothness: 1.0,
            ..Default::default()
        });
        let items = vec![cube, floor];
        let bulb = |strength: f32| Light {
            kind: LightKind::Point,
            position: Vec3::new(0.0, 3.0, -0.5),
            color: Vec3::splat(strength),
            range: 10.0,
            shadow: None,
            ..cube_view.lights[0]
        };
        let mut shade = |lights: Vec<Light>| -> f32 {
            view.lights = lights;
            let mut sum = 0.0f32;
            // Frames enough for the choices to average out.
            for frame in 0..24 {
                renderer.render(&mut target, &view, &items);
                if frame >= 16 {
                    let Some(img) = renderer.read_pixels(&target) else {
                        unreachable!()
                    };
                    // The floor's half of the picture: the reflection, not the cube.
                    sum += img.rgba[img.rgba.len() / 2..]
                        .chunks(4)
                        .map(|p| f32::from(p[0]))
                        .sum::<f32>();
                }
            }
            sum
        };
        let one = shade(vec![bulb(8.0)]);
        let many = shade((0..8).map(|_| bulb(1.0)).collect());
        assert!(one > 1000.0, "the cube is reflected: {one}");
        let ratio = many / one;
        assert!(
            (0.8..1.25).contains(&ratio),
            "one {one}, eight {many}: {ratio}"
        );
    }

    /// A mirror floor seen from above, a red cube above it out of the picture: screen-space
    /// reflections can't show what isn't on screen; traced ones can, with ray tracing on
    /// for the project. Asked for without it, reflections stay screen-space.
    #[test]
    fn traced_reflections_show_what_is_off_screen() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        renderer.build_rays_at_once(true);
        let size = 128usize;
        let mut target = Target::new(&device, [size as u32, size as u32]);
        let (cube_view, items) = red_cube_view();
        let mut view = View::new(
            glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 3.0, 3.0), Vec3::ZERO, Vec3::Y),
            cube_view.proj,
            false,
            0.1,
            100.0,
        );
        view.clear = Clear::Color(Vec3::new(0.02, 0.02, 0.03));
        view.lights = cube_view.lights.clone();
        view.lights[0].direction = Vec3::new(0.2, -1.0, 0.3).normalize();
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.05);
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ssr = true;
        view.post.ssr_intensity = 1.0;
        view.post.ssr_distance = 20.0;
        let mut cube = items[0].clone();
        cube.model =
            Mat4::from_translation(Vec3::new(0.0, 3.0, -3.0)) * Mat4::from_scale(Vec3::splat(2.0));
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(20.0));
        floor.id = 8;
        floor.material = Arc::new(Material {
            key: "mirror".into(),
            base_color: [0.9, 0.9, 0.9, 1.0],
            metallic: 1.0,
            smoothness: 1.0,
            ..Default::default()
        });
        let items = vec![cube, floor];
        let mut shade = |capable: bool, traced: bool| -> u32 {
            view.quality.ray_tracing = capable;
            view.post.ssr_ray_traced = traced;
            // A few frames: the first builds the hierarchy for rays.
            for _ in 0..3 {
                renderer.render(&mut target, &view, &items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
                .chunks(4)
                .map(|p| u32::from(p[0]).saturating_sub(u32::from(p[1])))
                .sum()
        };
        let screen = shade(true, false);
        let traced = shade(true, true);
        let incapable = shade(false, true);
        assert!(traced > screen + 2000, "reflected: {screen} -> {traced}");
        assert_eq!(incapable, screen, "without ray tracing: screen-space");
    }

    /// What a traced reflection meets is lit by the light probes round it (no realtime global
    /// illumination there): a grey cube in the dark, lit red by its probes, reflects red.
    #[test]
    fn traced_reflections_light_what_they_meet_by_its_light_probes() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let size = 128usize;
        let (cube_view, items) = red_cube_view();
        let mut view = View::new(
            glam::camera::rh::view::look_at_mat4(Vec3::new(0.0, 3.0, 3.0), Vec3::ZERO, Vec3::Y),
            cube_view.proj,
            false,
            0.1,
            100.0,
        );
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ssr = true;
        view.quality.ray_tracing = true;
        view.post.ssr_intensity = 1.0;
        view.post.ssr_distance = 20.0;
        view.post.ssr_ray_traced = true;
        let mut cube = items[0].clone();
        cube.model =
            Mat4::from_translation(Vec3::new(0.0, 3.0, -3.0)) * Mat4::from_scale(Vec3::splat(2.0));
        cube.material = Arc::new(Material {
            key: "grey".into(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            ..Default::default()
        });
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(20.0));
        floor.id = 8;
        floor.material = Arc::new(Material {
            key: "mirror".into(),
            base_color: [0.9, 0.9, 0.9, 1.0],
            metallic: 1.0,
            smoothness: 1.0,
            ..Default::default()
        });
        let red = |light: Option<Arc<[f32; light_probes::SH]>>| -> u32 {
            let mut renderer = Renderer::new(&device, &queue);
            renderer.build_rays_at_once(true);
            let mut target = Target::new(&device, [size as u32, size as u32]);
            let mut lit = cube.clone();
            lit.light = light;
            let items = vec![lit, floor.clone()];
            for _ in 0..3 {
                renderer.render(&mut target, &view, &items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            // The floor's half of the picture, below the cube (out of the picture itself).
            img.rgba[img.rgba.len() / 2..]
                .chunks(4)
                .map(|p| u32::from(p[0]).saturating_sub(u32::from(p[1])))
                .sum()
        };
        let mut sh = [0.0f32; light_probes::SH];
        sh[0] = 8.0;
        let dark = red(None);
        let lit = red(Some(Arc::new(sh)));
        assert!(
            lit > dark + 2000,
            "its probes' light reflected: {dark} -> {lit}"
        );
    }

    /// A track's shiny floor seen from low down, boxes and posts along it: their reflections
    /// are whole. Rays stepped evenly in the view's meters (each step meters long far off)
    /// hit and missed by turns from one row of the floor to the next: stripes.
    #[test]
    fn shiny_floors_reflect_without_stripes() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let (w, h) = (640usize, 360usize);
        let mut target = Target::new(&device, [w as u32, h as u32]);
        let (cube_view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 1.2, 0.0);
        let proj =
            glam::camera::rh::proj::directx::perspective(1.0, w as f32 / h as f32, 0.1, 500.0);
        let mut view = View::new(
            glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 0.9, -20.0), Vec3::Y),
            proj,
            false,
            0.1,
            500.0,
        );
        view.clear = Clear::Color(Vec3::new(0.3, 0.45, 0.8));
        view.lights = cube_view.lights.clone();
        view.lights[0].direction = Vec3::new(0.3, -1.0, -0.5).normalize();
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.3);
        view.quality.bloom = false;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ssr = true;
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(40.0));
        floor.id = 8;
        floor.material = Arc::new(Material {
            key: "floor".into(),
            base_color: [0.3, 0.3, 0.3, 1.0],
            metallic: 0.3,
            smoothness: 0.8,
            ..Default::default()
        });
        let mut all = vec![floor];
        let mut id = 20;
        for (x, z, sx, sy, sz, c) in [
            (
                -4.0f32,
                -12.0f32,
                1.8f32,
                1.3f32,
                4.0f32,
                [0.9f32, 0.1, 0.1],
            ),
            (3.0, -25.0, 1.8, 1.3, 4.0, [0.1, 0.3, 0.9]),
            (-6.0, -40.0, 0.3, 6.0, 0.3, [0.9, 0.9, 0.2]),
            (6.0, -18.0, 0.3, 5.0, 0.3, [0.9, 0.9, 0.9]),
            (0.0, -70.0, 30.0, 3.0, 1.0, [0.2, 0.8, 0.3]),
            (-9.0, -30.0, 0.5, 1.0, 50.0, [0.8, 0.5, 0.2]),
            (9.0, -30.0, 0.5, 1.0, 50.0, [0.8, 0.5, 0.2]),
        ] {
            let mut b = items[0].clone();
            b.model = Mat4::from_scale_rotation_translation(
                Vec3::new(sx, sy, sz),
                glam::Quat::IDENTITY,
                Vec3::new(x, sy * 0.5, z),
            );
            b.id = id;
            id += 1;
            b.material = Arc::new(Material {
                key: format!("box{id}"),
                base_color: [c[0], c[1], c[2], 1.0],
                smoothness: 0.3,
                ..Default::default()
            });
            all.push(b);
        }
        let mut shade = |intensity: f32| -> Vec<u8> {
            view.post.ssr_intensity = intensity;
            view.post.ssr_blur = 0.0;
            view.post.ssr_max_roughness = 0.6;
            view.post.ssr_distance = 60.0;
            view.post.ssr_steps = 32;
            view.post.ssr_thickness = 0.3;
            renderer.render(&mut target, &view, &all);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        // The floor under the red box, where it's reflected: how red, and how often the red
        // jumps from one row to the next.
        let measure = |img: &[u8]| {
            let redness = |x: usize, y: usize| {
                let i = (y * w + x) * 4;
                i32::from(img[i]) - i32::from(img[i + 1])
            };
            let (mut red, mut jumps) = (0i32, 0u32);
            for x in w * 165 / 640..w * 215 / 640 {
                for y in h * 216 / 360..h * 250 / 360 {
                    red += redness(x, y).max(0);
                    if (redness(x, y) - redness(x, y + 1)).abs() > 12 {
                        jumps += 1;
                    }
                }
            }
            (red, jumps)
        };
        let (plain, _) = measure(&shade(0.0));
        let (red, jumps) = measure(&shade(1.0));
        assert!(red > plain + 40_000, "reflected: {plain} -> {red}");
        assert!(jumps < 40, "{jumps} jumps from row to row: stripes");
    }

    /// God rays: with the sun ahead, behind a cube, light streams out round it (the image
    /// brighter than without); with the sun behind the camera, nothing changes.
    /// A probe baked from a panorama looks each way where the sky would show it: red above,
    /// blue below, yellow towards +X, green towards -X; its +Z face, as a cubemap keeps it,
    /// green on its left (-X) and yellow on its right.
    #[test]
    fn probes_baked_from_a_panorama_look_where_the_sky_would() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let (w, h) = (64usize, 32usize);
        let mut hdr = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let v = (y as f32 + 0.5) / h as f32;
                let u = (x as f32 + 0.5) / w as f32;
                let c: [f32; 4] = if v < 0.25 {
                    [1.0, 0.0, 0.0, 1.0]
                } else if v > 0.75 {
                    [0.0, 0.0, 1.0, 1.0]
                } else if u >= 0.5 {
                    [1.0, 1.0, 0.0, 1.0]
                } else {
                    [0.0, 1.0, 0.0, 1.0]
                };
                hdr.extend(c.map(post::half_bits));
            }
        }
        let image = ImageData {
            width: w as u32,
            height: h as u32,
            rgba: vec![0; w * h * 4],
            bc: None,
            hdr,
        };
        let Some(probe) = renderer.bake_probe_from_panorama(&image) else {
            unreachable!("read back");
        };
        assert_eq!(
            (probe.size, probe.mips),
            (probes::PROBE_SIZE, probes::PROBE_MIPS)
        );
        let n = probe.size as usize;
        let at = |face: usize, x: usize, y: usize| -> [f32; 3] {
            let i = (face * n * n + y * n + x) * 4;
            [0, 1, 2].map(|k| half_to_f32(probe.data[i + k]))
        };
        let near =
            |c: [f32; 3], want: [f32; 3]| c.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.2);
        let mid = n / 2;
        for (face, want) in [
            (0, [1.0, 1.0, 0.0]),
            (1, [0.0, 1.0, 0.0]),
            (2, [1.0, 0.0, 0.0]),
            (3, [0.0, 0.0, 1.0]),
        ] {
            let c = at(face, mid, mid);
            assert!(near(c, want), "face {face}: {c:?}, not {want:?}");
        }
        let (left, right) = (at(4, n / 8, mid), at(4, n - 1 - n / 8, mid));
        assert!(
            near(left, [0.0, 1.0, 0.0]) && near(right, [1.0, 1.0, 0.0]),
            "+Z: left {left:?}, right {right:?}"
        );
        // Not a high dynamic range image: nothing.
        let ldr = ImageData {
            hdr: Vec::new(),
            ..image
        };
        assert!(renderer.bake_probe_from_panorama(&ldr).is_none());
    }

    /// Light probes light what's among them: a green probe turns the cube's ambient light
    /// green. A probe baked beside a red cube lit white all round sees red that way.
    #[test]
    fn light_probes_light_objects_and_bake_what_surrounds_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.lights.clear();
        // A white cube, lit only by its ambient light.
        let mut white = (*items[0].material).clone();
        white.key = "white".into();
        white.base_color = [1.0; 4];
        items[0].material = Arc::new(white);
        let mut look = |items: &[DrawItem]| {
            renderer.render(&mut target, &view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let i = (32 * 64 + 32) * 4;
            [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
        };
        let sky = look(&items);
        let mut green = [0.0f32; light_probes::SH];
        green[1] = 1.0 / 0.282_095;
        items[0].light = Some(Arc::new(green));
        let lit = look(&items);
        assert!(
            lit[1] > 200 && lit[0] < 30 && lit[2] < 30,
            "{sky:?} -> {lit:?}"
        );
        // Baked: a red cube in white ambient light, the probe to its +X side.
        let (mut template, mut items) = red_cube_view();
        template.lights.clear();
        template.environment.ambient_color = Vec3::ONE;
        items[0].light = None;
        let baked = renderer.bake_light_probe(&template, &items, Vec3::new(2.0, 0.0, 0.0));
        let Some(sh) = baked else {
            unreachable!("baked")
        };
        let towards = light_probes::evaluate(&sh, Vec3::NEG_X);
        let away = light_probes::evaluate(&sh, Vec3::X);
        assert!(towards.x > towards.y * 3.0 && towards.x > 0.01, "{towards}");
        assert!(towards.x > away.x * 2.0, "{towards} {away}");
    }

    /// More objects than one query set holds are tested for occlusion (in several), and
    /// those behind a wall are left out.
    #[test]
    fn thousands_of_objects_are_tested_for_occlusion() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        // (Read back: culling on the GPU is tested apart.)
        renderer.gpu_culling = false;
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.occlusion_culling = true;
        // A wall in front, and small cubes behind it.
        items[0].model = Mat4::from_scale(Vec3::new(8.0, 8.0, 0.2));
        items[0].id = 1;
        let cube = items[0].clone();
        for i in 0..5000u32 {
            let mut it = cube.clone();
            let (x, y) = ((i % 70) as f32 * 0.05 - 1.75, (i / 70) as f32 * 0.05 - 1.75);
            it.model =
                Mat4::from_translation(Vec3::new(x, y, -2.0)) * Mat4::from_scale(Vec3::splat(0.02));
            it.id = i + 2;
            items.push(it);
        }
        for _ in 0..6 {
            renderer.render(&mut target, &view, &items);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
        assert!(
            renderer.occluded > 4096,
            "most of the cubes behind the wall: {}",
            renderer.occluded
        );
    }

    /// The largest scale, worked out from the axes alone, is what decomposing gave, to the
    /// bit: flipped, sheared, scaled and turned matrices.
    #[test]
    fn the_largest_scale_is_what_decomposing_gave() {
        let mut seed = 7u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
        };
        for k in 0..2000 {
            let scale = Vec3::new(rnd() * 5.0, rnd() * 5.0, rnd() * 5.0);
            let rot = glam::Quat::from_euler(glam::EulerRot::YXZ, rnd() * 3.0, rnd() * 3.0, rnd());
            let mut m = Mat4::from_scale_rotation_translation(scale, rot.normalize(), Vec3::ONE);
            if k % 3 == 0 {
                m.x_axis.y += rnd();
            }
            let (s, _, _) = m.to_scale_rotation_translation();
            assert_eq!(
                max_scale(&m).to_bits(),
                s.abs().max_element().to_bits(),
                "{m}"
            );
        }
    }

    #[test]
    fn god_rays_stream_from_the_sun_round_what_hides_it() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let size = 96usize;
        let mut target = Target::new(&device, [size as u32, size as u32]);
        let (mut view, items) = red_cube_view();
        view.clear = Clear::Color(Vec3::splat(0.6));
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        let mut shade = |view: &View| -> u64 {
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
                .chunks(4)
                .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
                .sum()
        };
        // The sun ahead, straight behind the cube.
        view.lights[0].direction = Vec3::Z;
        view.post.godrays_intensity = 0.0;
        let plain = shade(&view);
        view.post.godrays_intensity = 2.0;
        view.post.godrays_threshold = 0.2;
        let rays = shade(&view);
        assert!(rays > plain + plain / 50, "brighter: {plain} -> {rays}");
        // Behind the camera: no shafts.
        view.lights[0].direction = Vec3::NEG_Z;
        let behind = shade(&view);
        view.post.godrays_intensity = 0.0;
        let behind_plain = shade(&view);
        assert_eq!(behind, behind_plain);
    }

    /// Realtime global illumination: the sun on a red wall lights the white floor beside it
    /// red, after a few frames of tracing; without it, the floor's ambient light is the sky's.
    #[test]
    fn realtime_global_illumination_bounces_light_per_pixel() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [48, 48]);
        let eye = Vec3::new(0.0, 2.0, 4.0);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 0.0, 0.0), Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(look, proj, false, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.05);
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::splat(0.05);
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        // The sun, lighting the wall's face towards the floor's middle.
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::new(1.0, -1.0, 0.0).normalize(),
            color: Vec3::splat(1.5),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        });
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(0.6));
        floor.id = 1;
        floor.material = Arc::new(Material {
            key: "grey".into(),
            base_color: [0.4, 0.4, 0.4, 1.0],
            ..Default::default()
        });
        let mut wall = items[0].clone();
        wall.model = Mat4::from_translation(Vec3::new(2.0, 1.0, 0.0))
            * Mat4::from_scale(Vec3::new(0.2, 2.0, 6.0));
        wall.id = 2;
        let all = [floor, wall];
        let mut floor_red = |view: &View, frames: usize| {
            let mut last = 0i64;
            for _ in 0..frames {
                renderer.render(&mut target, view, &all);
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                std::thread::sleep(std::time::Duration::from_millis(5));
                let Some(img) = renderer.read_pixels(&target) else {
                    unreachable!()
                };
                // The floor beside the wall: red over green.
                last = img.rgba[(36 * 48 + 30) * 4..]
                    .chunks(4)
                    .take(8)
                    .map(|p| i64::from(p[0]) - i64::from(p[1]))
                    .sum();
            }
            last
        };
        let off = floor_red(&view, 2);
        view.realtime_gi = Some(RealtimeGi {
            spacing: 1.0,
            intensity: 1.0,
            keep: 0.5,
            update: true,
            bounds: None,
            per_pixel: false,
        });
        let on = floor_red(&view, 40);
        assert!(on > off + 40, "{off} -> {on}");
        assert!(renderer.ddgi.as_ref().is_some_and(|d| d.shape.2[0] >= 2));
        // A volume's box: the grid fills it rather than the scene's, as close as asked.
        let lo = Vec3::new(1.0, 0.0, -1.0);
        let hi = Vec3::new(3.0, 2.0, 1.0);
        if let Some(g) = &mut view.realtime_gi {
            g.bounds = Some((lo, hi));
        }
        renderer.render(&mut target, &view, &all);
        let Some(d) = renderer.ddgi.as_ref() else {
            unreachable!("traced above")
        };
        assert_eq!((d.shape.1, d.shape.2), (1.0, [4, 4, 4]));
        let first = d.shape.0;
        assert!(
            (first - (lo + hi) * 0.5 + Vec3::splat(1.5)).length() < 1e-4,
            "{first}"
        );
        // Its lights' buffer is kept from frame to frame, not made each time.
        let kept = renderer.ddgi_lights.clone();
        assert!(kept.is_some());
        renderer.render(&mut target, &view, &all);
        assert_eq!(renderer.ddgi_lights, kept);
        // Per pixel: the floor as red, from rays of its own (no probes made). Without the
        // cache's light for the bounces after the first, as red: the floor's first bounce
        // is the wall's direct light.
        let mut renderer = Renderer::new(&device, &queue);
        let mut red = |view: &View, frames: usize| {
            let mut last = 0i64;
            for _ in 0..frames {
                renderer.render(&mut target, view, &all);
                let Some(img) = renderer.read_pixels(&target) else {
                    unreachable!()
                };
                last = img.rgba[(36 * 48 + 30) * 4..]
                    .chunks(4)
                    .take(8)
                    .map(|p| i64::from(p[0]) - i64::from(p[1]))
                    .sum();
            }
            last
        };
        if let Some(g) = &mut view.realtime_gi {
            g.per_pixel = true;
            g.bounds = None;
        }
        let per_pixel = red(&view, 40);
        eprintln!("per pixel: {off} -> {per_pixel} (probes: {on})");
        assert!(per_pixel > off + 40, "{off} -> {per_pixel}");
        assert!(renderer.ddgi.is_none(), "no probes");
    }

    /// Per-pixel GI's cache lights what has no per-pixel light of its own: glass (what's
    /// behind it is on screen), what a ray-traced reflection lands on, and a probe's capture.
    /// A floor beside a red wall the sun lights: each of them brighter, or redder, than with
    /// no realtime GI.
    #[test]
    fn per_pixel_gi_cache_lights_glass_reflections_and_captures() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let size = 64usize;
        let eye = Vec3::new(0.0, 2.0, 4.0);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(look, proj, false, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.05);
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::splat(0.05);
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::new(1.0, -1.0, 0.0).normalize(),
            color: Vec3::splat(1.5),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        });
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(0.6));
        floor.id = 1;
        floor.material = Arc::new(Material {
            key: "grey".into(),
            base_color: [0.4, 0.4, 0.4, 1.0],
            ..Default::default()
        });
        let mut wall = items[0].clone();
        wall.model = Mat4::from_translation(Vec3::new(2.0, 1.0, 0.0))
            * Mat4::from_scale(Vec3::new(0.2, 2.0, 6.0));
        wall.id = 2;
        // A small square facing the eye (+z), out of the sun's light (it shines along x).
        let square = |at: Vec3, id: u32, material: Material| {
            let mut q = floor.clone();
            q.model = Mat4::from_translation(at)
                * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
                * Mat4::from_scale(Vec3::splat(0.05));
            q.id = id;
            q.material = Arc::new(material);
            q
        };
        // Its middle's pixels' red, green and blue, added up (3 x 3).
        let middle = |img: &ImageData, at: Vec3| -> [u32; 3] {
            let c = view.view_proj() * at.extend(1.0);
            let x = ((c.x / c.w * 0.5 + 0.5) * size as f32) as usize;
            let y = ((0.5 - c.y / c.w * 0.5) * size as f32) as usize;
            let mut sum = [0u32; 3];
            for dy in 0..3 {
                for dx in 0..3 {
                    let i = ((y + dy - 1) * size + x + dx - 1) * 4;
                    for (k, s) in sum.iter_mut().enumerate() {
                        *s += u32::from(img.rgba[i + k]);
                    }
                }
            }
            sum
        };
        let per_pixel = Some(RealtimeGi {
            spacing: 1.0,
            intensity: 1.0,
            keep: 0.5,
            update: true,
            bounds: None,
            per_pixel: true,
        });
        let run = |view: &View, items: &[DrawItem]| -> (Renderer, ImageData) {
            let mut renderer = Renderer::new(&device, &queue);
            renderer.build_rays_at_once(true);
            let mut target = Target::new(&device, [size as u32, size as u32]);
            for _ in 0..40 {
                renderer.render(&mut target, view, items);
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            (renderer, img)
        };
        // Glass: a white square drawn see-through (whole), lit by the cache round it.
        let glass_at = Vec3::new(1.0, 0.6, 0.8);
        let at = glass_at;
        let glass = square(
            at,
            3,
            Material {
                key: "glass".into(),
                base_color: [1.0, 1.0, 1.0, 1.0],
                surface: Surface::Transparent,
                ..Default::default()
            },
        );
        let scene = [floor.clone(), wall.clone(), glass.clone()];
        let (_, img) = run(&view, &scene);
        let dark = middle(&img, at).iter().sum::<u32>();
        let mut lit = view.clone();
        lit.realtime_gi = per_pixel;
        let (_, img) = run(&lit, &scene);
        let glass_lit = middle(&img, at).iter().sum::<u32>();
        // A ray-traced mirror facing the eye, showing the floor by the wall.
        let at = Vec3::new(1.2, 0.5, 0.5);
        let mirror = square(
            at,
            4,
            Material {
                key: "mirror".into(),
                base_color: [0.9, 0.9, 0.9, 1.0],
                metallic: 1.0,
                smoothness: 1.0,
                ..Default::default()
            },
        );
        let scene = [floor.clone(), wall.clone(), mirror];
        let mut shiny = view.clone();
        shiny.quality.ssr = true;
        shiny.quality.ray_tracing = true;
        shiny.post.ssr_intensity = 1.0;
        shiny.post.ssr_distance = 20.0;
        shiny.post.ssr_ray_traced = true;
        let red = |c: [u32; 3]| i64::from(c[0]) - i64::from(c[1]);
        let (_, img) = run(&shiny, &scene);
        let plain = red(middle(&img, at));
        shiny.realtime_gi = per_pixel;
        let (mut renderer, img) = run(&shiny, &scene);
        let reflected = red(middle(&img, at));
        // A light probe baked by the wall sees the floor lit by the cache (its first
        // coefficient's red over green).
        let probe = Vec3::new(1.4, 0.4, 0.0);
        let band = |sh: [f32; light_probes::SH]| sh[0] - sh[1];
        let Some(captured) = renderer.bake_light_probe(&shiny, &scene, probe) else {
            unreachable!()
        };
        let (mut renderer, _) = run(&view, &scene);
        let Some(unlit) = renderer.bake_light_probe(&view, &scene, probe) else {
            unreachable!()
        };
        let (unlit, captured) = (band(unlit), band(captured));
        assert!(glass_lit > dark + 200, "glass: {dark} -> {glass_lit}");
        assert!(reflected > plain + 80, "mirror: {plain} -> {reflected}");
        assert!(captured > unlit + 0.06, "probe: {unlit} -> {captured}");
        // A second, smaller view starting its own per-pixel GI long after the first (a game
        // view opened beside the scene's), the two drawn in turn: they add to the cache, not
        // empty it for each other (cells' ages counted in the cache's frames, not each
        // view's): the glass stays lit.
        let mut renderer = Renderer::new(&device, &queue);
        renderer.build_rays_at_once(true);
        let mut big = Target::new(&device, [size as u32, size as u32]);
        let mut small = Target::new(&device, [size as u32 / 2, size as u32 / 2]);
        let scene = [floor.clone(), wall.clone(), glass.clone()];
        for _ in 0..130 {
            renderer.render(&mut big, &lit, &scene);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
        for _ in 0..6 {
            renderer.render(&mut small, &lit, &scene);
            renderer.render(&mut big, &lit, &scene);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
        let Some(img) = renderer.read_pixels(&big) else {
            unreachable!()
        };
        let shared = middle(&img, glass_at).iter().sum::<u32>();
        assert!(
            shared > dark + 200,
            "glass beside a new view: {dark} -> {shared}"
        );
    }

    /// Subsurface: light wraps past where a surface turns away, in its colour (a floor lit
    /// from just below its horizon shows red, an ordinary one nothing); and from behind, it
    /// comes through as the surface is thin (none through a thick one).
    #[test]
    fn subsurface_wraps_light_and_lets_it_through() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [16, 16]);
        let eye = Vec3::new(0.0, 4.0, 0.01);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::orthographic(-1.0, 1.0, -1.0, 1.0, 0.1, 10.0);
        let mut view = View::new(look, proj, true, 0.1, 10.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        let sun = |direction: Vec3| Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: direction.normalize(),
            color: Vec3::splat(3.0),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        };
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let floor = |subsurface: Option<Subsurface>| {
            let mut f = items[0].clone();
            f.mesh_key = "builtin:plane".into();
            f.mesh = plane.clone();
            f.model = Mat4::from_scale(Vec3::splat(0.5));
            f.material = Arc::new(Material {
                key: format!("{subsurface:?}"),
                base_color: [1.0, 1.0, 1.0, 1.0],
                specular_highlights: false,
                reflections: false,
                subsurface,
                ..Default::default()
            });
            f
        };
        let skin = |thickness: f32| {
            Some(Subsurface {
                color: [1.0, 0.1, 0.05],
                spread: 1.0,
                thickness,
            })
        };
        let mut rgb = |view: &View, item: DrawItem| {
            renderer.render(&mut target, view, &[item]);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let i = (8 * 16 + 8) * 4;
            [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]].map(u32::from)
        };
        // Just below the floor's horizon: from the side, a little from under it.
        view.lights = vec![sun(Vec3::new(-1.0, 0.25, 0.0))];
        let [r, ..] = rgb(&view, floor(None));
        assert!(r < 3, "ordinary: unlit ({r})");
        let [r, g, _] = rgb(&view, floor(skin(1.0)));
        assert!(
            r > 40 && r > g * 3,
            "subsurface: red past its shadow's edge ({r}, {g})"
        );
        // Straight from below: through it only as it's thin.
        view.lights = vec![sun(Vec3::Y)];
        let [r, ..] = rgb(&view, floor(skin(1.0)));
        assert!(r < 3, "thick: none through ({r})");
        let [r, g, _] = rgb(&view, floor(skin(0.0)));
        assert!(r > 40 && r > g * 2, "thin: red through ({r}, {g})");
    }

    /// Subsurface softens a shadow's edge, not its middle: where a shadow lets a little light
    /// leak (here a twentieth), skin stays dark, not lit red across its whole dark side.
    #[test]
    fn subsurface_keeps_deep_shadows_dark() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [96, 96]);
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 2.0, 3.5);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        view.eye = eye;
        view.quality.shadow_resolution = 512;
        view.quality.soft_shadows = false;
        view.environment.ambient_color = Vec3::ZERO;
        view.post.tonemapper = Tonemapper::None;
        view.lights[0].direction = Vec3::new(-1.0, -0.6, -0.2).normalize();
        view.lights[0].shadow = Some(LightShadow {
            filter: ShadowFilter::Hard,
            strength: 0.95,
            bias: 0.02,
            normal_bias: 0.02,
            size: 0.0,
            contact: 0.0,
        });
        let floor = |subsurface: Option<Subsurface>| {
            let mut f = items[0].clone();
            f.model = Mat4::from_scale_rotation_translation(
                Vec3::new(8.0, 0.1, 8.0),
                glam::Quat::IDENTITY,
                Vec3::new(0.0, -0.55, 0.0),
            );
            f.id = 8;
            f.material = Arc::new(Material {
                key: format!("floor {subsurface:?}"),
                base_color: [1.0, 1.0, 1.0, 1.0],
                specular_highlights: false,
                reflections: false,
                subsurface,
                ..Default::default()
            });
            f
        };
        let mut shade = |subsurface: Option<Subsurface>| -> Vec<u8> {
            renderer.render(&mut target, &view, &[items[0].clone(), floor(subsurface)]);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let plain = shade(None);
        let skin = shade(Some(Subsurface {
            color: [1.0, 0.1, 0.05],
            spread: 1.0,
            thickness: 1.0,
        }));
        // The floor (green: the cube is red), in full light and in the shadow.
        let floor_px: Vec<usize> = (0..plain.len() / 4)
            .filter(|i| plain[i * 4 + 1] > 0)
            .collect();
        let lit = floor_px
            .iter()
            .map(|i| plain[i * 4 + 1])
            .max()
            .unwrap_or_default();
        let deep: Vec<usize> = floor_px
            .iter()
            .copied()
            .filter(|i| u32::from(plain[i * 4 + 1]) * 2 < u32::from(lit))
            .collect();
        assert!(
            lit > 100 && deep.len() > 20,
            "a lit floor and a shadow ({lit}, {})",
            deep.len()
        );
        // Red in the shadow: the cube's bounce on both; the skin's own scattering adds little.
        let red = |img: &[u8]| {
            deep.iter().map(|i| u32::from(img[i * 4])).sum::<u32>() / deep.len() as u32
        };
        let (plain_red, skin_red) = (red(&plain), red(&skin));
        assert!(
            skin_red <= plain_red + 12,
            "skin in the shadow stays dark ({skin_red}, an ordinary surface {plain_red})"
        );
    }

    /// Screen-space subsurface: a narrow spot on skin spreads its light past the spot's
    /// edge, as far as light goes under skin (without it, nothing lights past the edge); an
    /// ordinary surface keeps its edge.
    #[test]
    fn subsurface_spreads_light_across_the_screen() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let eye = Vec3::new(0.0, 4.0, 0.01);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::orthographic(-0.1, 0.1, -0.1, 0.1, 0.1, 10.0);
        let mut view = View::new(look, proj, true, 0.1, 10.0);
        view.orthographic = true;
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        // A spot 5 cm across on the floor, its edge sharp.
        view.lights.push(Light {
            kind: LightKind::Spot,
            position: Vec3::new(0.0, 0.5, 0.0),
            direction: Vec3::NEG_Y,
            color: Vec3::splat(20.0),
            range: 2.0,
            inner_cos: 0.99505,
            outer_cos: 0.995,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        });
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let floor = |subsurface: Option<Subsurface>| {
            let mut f = items[0].clone();
            f.mesh_key = "builtin:plane".into();
            f.mesh = plane.clone();
            f.model = Mat4::from_scale(Vec3::splat(0.05));
            f.material = Arc::new(Material {
                key: format!("{subsurface:?}"),
                base_color: [1.0, 1.0, 1.0, 1.0],
                specular_highlights: false,
                reflections: false,
                subsurface,
                ..Default::default()
            });
            f
        };
        let skin = Some(Subsurface {
            color: [1.0, 0.2, 0.1],
            spread: 1.0,
            thickness: 1.0,
        });
        // The red along the middle row.
        let mut row = |view: &View, item: DrawItem| {
            renderer.render(&mut target, view, &[item]);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            (0..64)
                .map(|x| u32::from(img.rgba[(32 * 64 + x) * 4]))
                .collect::<Vec<_>>()
        };
        view.quality.subsurface = false;
        let off = row(&view, floor(skin));
        // Where the spot ends, and 4 pixels (a centimetre) past it.
        let edge = (32..60).find(|&x| off[x] < 3).unwrap_or(59);
        let past = edge + 4;
        assert!(off[32] > 100, "lit: {}", off[32]);
        assert!(
            edge < 50 && off[past] < 3,
            "off: nothing past the edge ({edge})"
        );
        view.quality.subsurface = true;
        let plain = row(&view, floor(None))[past];
        assert!(plain < 3, "ordinary: nothing past the edge ({plain})");
        let on = row(&view, floor(skin));
        let (middle, spread) = (on[32], on[past]);
        assert!(middle > 60, "still lit: {middle}");
        assert!(spread > 10, "on: spread past the edge ({spread})");
        // With screen-space reflections too (where the GPU takes both's images at once).
        if device.limits().max_color_attachment_bytes_per_sample >= 36 {
            view.quality.ssr = true;
            view.post.ssr_intensity = 1.0;
            let both = row(&view, floor(skin))[past];
            assert!(both > 10, "with reflections: {both}");
        }
    }

    /// Light layers: with them on, a light lights only what's on its layers (the floor on
    /// layer 2 lit, the one on layer 1 not); off, every light lights everything.
    #[test]
    fn light_layers_choose_what_lights_light() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [32, 16]);
        let eye = Vec3::new(0.0, 4.0, 0.01);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::orthographic(-4.0, 4.0, -2.0, 2.0, 0.1, 10.0);
        let mut view = View::new(look, proj, true, 0.1, 10.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::NEG_Y,
            color: Vec3::splat(1.0),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: 0b10,
            cookie: None,
        });
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let floor = |x: f32, layers: u8| {
            let mut f = items[0].clone();
            f.mesh_key = "builtin:plane".into();
            f.mesh = plane.clone();
            f.model = Mat4::from_translation(Vec3::new(x, 0.0, 0.0))
                * Mat4::from_scale(Vec3::splat(0.35));
            f.light_layers = layers;
            f.material = Arc::new(Material {
                key: "white".into(),
                base_color: [1.0, 1.0, 1.0, 1.0],
                ..Default::default()
            });
            f
        };
        let all = [floor(-2.0, 0b01), floor(2.0, 0b10)];
        let mut sides = |view: &View| {
            renderer.render(&mut target, view, &all);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let at = |x: usize| u32::from(img.rgba[(8 * 32 + x) * 4]);
            (at(8), at(24))
        };
        let (left, right) = sides(&view);
        assert!(left > 100 && right > 100, "off: both lit ({left}, {right})");
        view.quality.light_layers = true;
        let (left, right) = sides(&view);
        assert!(left < 10, "layer 1, unlit: {left}");
        assert!(right > 100, "layer 2, lit: {right}");
    }

    /// The smoothest surfaces' highlights are as bright as GGX has them: a light 100 times too
    /// dim to light the floor still shows in its mirror direction (an epsilon held their peak
    /// at 8 where it's 393,000).
    #[test]
    fn the_smoothest_highlights_are_whole() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [16, 16]);
        // Straight down, lit from straight above: every pixel the mirror direction.
        let eye = Vec3::new(0.0, 4.0, 0.0);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::NEG_Z);
        let proj = glam::camera::rh::proj::directx::orthographic(-1.0, 1.0, -1.0, 1.0, 0.1, 10.0);
        let mut view = View::new(look, proj, true, 0.1, 10.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::NEG_Y,
            color: Vec3::splat(0.01),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        });
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(4.0));
        floor.material = Arc::new(Material {
            key: "black mirror".into(),
            base_color: [0.0, 0.0, 0.0, 1.0],
            metallic: 0.0,
            smoothness: 1.0,
            ..Default::default()
        });
        renderer.render(&mut target, &view, &[floor]);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let centre = u32::from(img.rgba[(8 * 16 + 8) * 4]);
        assert!(centre > 200, "its highlight: {centre}");
    }

    /// Lookup tables finish the image: tonemapping's takes it in LogC (a table that gives back
    /// what it's given shows mid grey at LogC's 0.39), colour grading's last (a table making
    /// everything blue, half of it showing, half blue).
    #[test]
    fn lookup_tables_finish_the_image() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [8, 8]);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(Mat4::IDENTITY, proj, false, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::splat(0.18));
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.bloom = false;
        view.post.tonemapper = Tonemapper::None;
        // A 2 × 2 × 2 table, each colour from `f` of where it is (0 or 1 a channel).
        let table = |key: &str, f: &dyn Fn([f32; 3]) -> [f32; 3]| {
            let mut rgba = Vec::new();
            for g in 0..2 {
                for x in 0..4 {
                    let c = f([(x % 2) as f32, g as f32, (x / 2) as f32]);
                    rgba.extend([c[0], c[1], c[2], 1.0]);
                }
            }
            Lookup {
                texture: Texture {
                    key: key.into(),
                    image: Arc::new(umbara_assets::mesh::ImageData::from_hdr(4, 2, &rgba)),
                    import: Default::default(),
                },
                contribution: 1.0,
            }
        };
        let mut middle = |view: &View| {
            renderer.render(&mut target, view, &[]);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let at = (4 * 8 + 4) * 4;
            [img.rgba[at], img.rgba[at + 1], img.rgba[at + 2]]
        };
        let plain = middle(&view);
        // 0.18 shown in sRGB.
        assert!(plain.iter().all(|&c| c.abs_diff(118) <= 2), "{plain:?}");
        view.post.tonemapper = Tonemapper::Lookup;
        view.post.tonemap_lookup = Some(table("same", &|c| c));
        let logc = middle(&view);
        // 0.391, linear, shown in sRGB: 167.
        assert!(logc.iter().all(|&c| c.abs_diff(167) <= 3), "{logc:?}");
        view.post.tonemapper = Tonemapper::None;
        view.post.tonemap_lookup = None;
        let mut blue = table("blue", &|_| [0.0, 0.0, 1.0]);
        blue.contribution = 0.5;
        view.post.grading_lookup = Some(blue);
        let half = middle(&view);
        // Half of 0.18 and half of blue (0.09, 0.09, 0.59) in sRGB.
        assert!(
            half[0].abs_diff(84) <= 3 && half[1].abs_diff(84) <= 3,
            "{half:?}"
        );
        assert!(half[2].abs_diff(201) <= 3, "{half:?}");
    }

    /// Realtime global illumination under a sky with a sun: no frame flashes. Every probe's
    /// rays turn the same way each frame, so one of them meeting the sun's tiny, bright disc
    /// would light every probe at once for a frame; the rays that miss read a blurred sky.
    #[test]
    fn realtime_global_illumination_does_not_flash_at_the_sun() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [32, 32]);
        let eye = Vec3::new(0.0, 3.0, 0.01);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(look, proj, false, 0.1, 100.0);
        view.environment.sky = SkyMode::Procedural;
        view.environment.sun_size = 0.2;
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::new(0.3, -1.0, 0.2).normalize(),
            color: Vec3::splat(0.05),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        });
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(0.6));
        floor.material = Arc::new(Material {
            key: "grey".into(),
            base_color: [0.5, 0.5, 0.5, 1.0],
            ..Default::default()
        });
        let all = [floor];
        let mut floor_light = |view: &View, frames: usize| {
            let mut each = Vec::new();
            for _ in 0..frames {
                renderer.render(&mut target, view, &all);
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                let Some(img) = renderer.read_pixels(&target) else {
                    unreachable!()
                };
                // The middle of the floor.
                let mut sum = 0.0;
                for y in 12..20 {
                    for x in 12..20 {
                        let at = (y * 32 + x) * 4;
                        sum += img.rgba[at..at + 3]
                            .iter()
                            .map(|&c| f64::from(c))
                            .sum::<f64>();
                    }
                }
                each.push(sum / 192.0);
            }
            each
        };
        let off = floor_light(&view, 2)[1];
        view.realtime_gi = Some(RealtimeGi {
            spacing: 1.0,
            intensity: 1.0,
            keep: 0.0,
            update: true,
            bounds: None,
            per_pixel: false,
        });
        // Its first frames trace nothing (the hierarchy is built on another thread).
        let mut gi: Vec<f64> = floor_light(&view, 160)[10..]
            .iter()
            .map(|l| l - off)
            .collect();
        gi.sort_by(f64::total_cmp);
        let (middle, most) = (gi[gi.len() / 2], gi[gi.len() - 1]);
        assert!(middle > 2.0, "the sky lights the floor: {middle}");
        assert!(most < middle * 1.5, "a frame flashed: {middle} -> {most}");
    }

    /// Screen-space global illumination: a sunlit red wall's light bounces onto the grey
    /// floor beside it (redder than without), each setting combination draws, and the
    /// debug view shows the bounce alone (black where nothing bounces).
    #[test]
    fn screen_space_gi_bounces_what_is_on_screen() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let eye = Vec3::new(0.0, 2.0, 4.0);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 0.0, 0.0), Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(look, proj, false, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.05);
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::splat(0.05);
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        view.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::new(1.0, -1.0, 0.0).normalize(),
            color: Vec3::splat(1.5),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        });
        let (_, items) = red_cube_view();
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(0.6));
        floor.id = 1;
        floor.material = Arc::new(Material {
            key: "grey".into(),
            base_color: [0.4, 0.4, 0.4, 1.0],
            ..Default::default()
        });
        let mut wall = items[0].clone();
        wall.model = Mat4::from_translation(Vec3::new(1.0, 1.0, 0.0))
            * Mat4::from_scale(Vec3::new(0.2, 2.0, 6.0));
        wall.id = 2;
        let all = [floor, wall];
        // The floor beside the wall: red over green; and how much shows at all.
        let mut look = |view: &View| {
            let mut out = (0i64, 0i64);
            for _ in 0..3 {
                renderer.render(&mut target, view, &all);
                let Some(img) = renderer.read_pixels(&target) else {
                    unreachable!()
                };
                // A block of floor left of the wall's foot.
                let block =
                    (84..96usize).flat_map(|y| (62..80usize).map(move |x| (y * 128 + x) * 4));
                out = (
                    block
                        .clone()
                        .map(|i| i64::from(img.rgba[i]) - i64::from(img.rgba[i + 1]))
                        .sum::<i64>()
                        / 20,
                    block.map(|i| i64::from(img.rgba[i])).sum(),
                );
            }
            out
        };
        let (off, _) = look(&view);
        let gi = Ssgi {
            intensity: 2.0,
            radius: 3.0,
            rays: 8,
            steps: 16,
            keep_shadows: 0.0,
            ..Default::default()
        };
        view.post.ssgi = Some(gi);
        let (on, _) = look(&view);
        assert!(on > off + 30, "the floor reddens: {off} -> {on}");
        for variant in [
            Ssgi { divisor: 1, ..gi },
            Ssgi {
                temporal: Some(0.85),
                divisor: 3,
                ..gi
            },
            Ssgi {
                ambient: Some((0.75, 0.5)),
                divisor: 4,
                refine: false,
                ..gi
            },
        ] {
            view.post.ssgi = Some(variant);
            let (red, _) = look(&view);
            assert!(red > off + 10, "{variant:?}: {off} -> {red}");
        }
        view.post.ssgi = Some(Ssgi { debug: true, ..gi });
        let (_, bright) = look(&view);
        assert!(bright > 0, "the bounce shows alone");

        // Shadows kept: with the sun grazing it the floor is dim (as in a shadow) beside a lit
        // wall; it takes the bounce's tint, at most twice as bright as it was, where all of it
        // lights it up.
        view.lights[0].direction = Vec3::new(1.0, -0.03, 0.0).normalize();
        view.post.ssgi = None;
        let (_, before) = look(&view);
        let strong = Ssgi {
            intensity: 4.0,
            ..gi
        };
        view.post.ssgi = Some(strong);
        let (_, all_of_it) = look(&view);
        view.post.ssgi = Some(Ssgi {
            keep_shadows: 1.0,
            ..strong
        });
        let (tint, kept) = look(&view);
        eprintln!("shadows kept: {before} -> {all_of_it} all, {kept} kept (red {tint})");
        view.post.ssgi = None;
        let (dim_red, _) = look(&view);
        assert!(tint > dim_red, "still tinted: {dim_red} -> {tint}");
        assert!(kept < all_of_it, "less than all: {kept} vs {all_of_it}");
        assert!(
            kept <= before * 2 + before / 20,
            "at most doubled: {before} -> {kept}"
        );
    }

    /// A floor's lightmap, lit by the sky alone, is even without anything over it, and
    /// darker under a box held over it; a floor drawn with it shows it.
    #[test]
    fn lightmaps_bake_the_sky_a_floor_sees() {
        let Some((device, queue, gpu)) = device() else {
            return;
        };
        bake_the_sky_a_floor_sees(&device, &queue);
        // On a device with ray queries too (the bake traces its own hierarchy there as well:
        // it failed, its pipeline reading the hardware's structure at other bindings).
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        if !adapter
            .features()
            .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
        {
            eprintln!("no ray queries on this GPU");
            return;
        }
        let mut d = wgpu::DeviceDescriptor {
            required_limits: gpu::limits(&adapter.limits()),
            ..Default::default()
        };
        gpu::add_ray_query(&adapter, &mut d);
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&d)) else {
            return;
        };
        assert!(hwrt::enabled(&device));
        bake_the_sky_a_floor_sees(&device, &queue);
        drop(gpu);
    }

    fn bake_the_sky_a_floor_sees(device: &wgpu::Device, queue: &wgpu::Queue) {
        let mut renderer = Renderer::new(device, queue);
        let (mut template, items) = red_cube_view();
        template.lights.clear();
        // An even sky (no sun to be found by a few rays only).
        template.environment.sky = SkyMode::Color;
        template.environment.sky_color = Vec3::ONE;
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut floor = items[0].clone();
        floor.mesh = Arc::new(umbara_assets::lightmap::unwrap(&plane));
        floor.mesh_key = "builtin:plane@lightmap".into();
        floor.model = Mat4::from_scale(Vec3::splat(0.4));
        floor.id = 2;
        let mut lid = items[0].clone();
        lid.model = Mat4::from_translation(Vec3::new(0.0, 0.6, 0.0))
            * Mat4::from_scale(Vec3::new(1.2, 0.1, 1.2));
        lid.id = 3;
        let size = [24u32, 24];
        let mut bake = |all: &[DrawItem]| {
            let target = lightmap::LightmapTarget {
                item: floor.clone(),
                rect: [1.0, 1.0, 0.0, 0.0],
            };
            let px = renderer.bake_lightmap(&template, all, &[target], size, 32, 1, &mut |_| {});
            let Some(px) = px else {
                unreachable!("read back")
            };
            let lit: Vec<f32> = px
                .iter()
                .filter(|p| p[3] > 0.0)
                .map(|p| p[0] + p[1] + p[2])
                .collect();
            assert!(lit.len() > 100, "{} texels covered", lit.len());
            let max = lit.iter().copied().fold(0.0f32, f32::max);
            let min = lit.iter().copied().fold(f32::MAX, f32::min);
            (min, max)
        };
        let (min, max) = bake(std::slice::from_ref(&floor));
        assert!(min > 0.0 && min / max > 0.8, "even: {min} {max}");
        let (min, max) = bake(&[floor.clone(), lid]);
        assert!(min / max < 0.6, "shaded under the box: {min} {max}");
        // Bigger than the GPU holds (its texels beyond what it binds, a side beyond its
        // textures'), or empty: none, not a failed buffer that ends the program.
        let most = device
            .limits()
            .max_storage_buffer_binding_size
            .min(device.limits().max_buffer_size);
        let side = (((most / 16) as f64).sqrt() as u32 + 1).min(16384);
        let wide = device.limits().max_texture_dimension_2d + 1;
        for size in [[side, side], [wide, 1], [0, 24]] {
            let target = lightmap::LightmapTarget {
                item: floor.clone(),
                rect: [1.0, 1.0, 0.0, 0.0],
            };
            let px = renderer.bake_lightmap(&template, &[], &[target], size, 1, 1, &mut |_| {});
            assert!(px.is_none(), "{size:?}");
        }
    }

    /// An object with a place in the view's lightmap takes its ambient light from it: a red
    /// lightmap turns a white cube red, where the sky's would leave it grey.
    #[test]
    fn lightmapped_objects_are_lit_by_their_lightmap() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [32, 32]);
        let (mut view, mut items) = red_cube_view();
        view.lights.clear();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::splat(0.3);
        items[0].material = Arc::new(Material {
            key: "white".into(),
            ..Default::default()
        });
        let mut look = |view: &View, items: &[DrawItem]| {
            renderer.render(&mut target, view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let c = (16 * 32 + 16) * 4;
            [img.rgba[c], img.rgba[c + 1], img.rgba[c + 2]]
        };
        let grey = look(&view, &items);
        let red = crate::post::half_bits(2.0);
        let zero = crate::post::half_bits(0.0);
        let one = crate::post::half_bits(1.0);
        view.lightmap = Some(Texture {
            key: "lightmap:test".into(),
            image: Arc::new(umbara_assets::ImageData {
                width: 2,
                height: 2,
                hdr: [red, zero, zero, one].repeat(4),
                ..Default::default()
            }),
            import: Default::default(),
        });
        items[0].lightmap = Some([1.0, 1.0, 0.0, 0.0]);
        let lit = look(&view, &items);
        assert!(grey[0].abs_diff(grey[1]) < 8, "{grey:?}");
        assert!(lit[0] > lit[1] + 60, "{grey:?} -> {lit:?}");
    }

    /// A realtime light probe in front of the red cube's lit face finds red light coming
    /// from it, after a few frames.
    #[test]
    fn realtime_light_probes_trace_what_surrounds_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [16, 16]);
        let (mut view, items) = red_cube_view();
        view.environment.ambient_color = Vec3::ONE;
        view.gi = vec![GiProbes {
            key: 7,
            positions: Arc::new(vec![Vec3::new(0.0, 0.0, 1.2), Vec3::new(0.0, 0.0, -5.0)]),
        }];
        let mut found = None;
        for _ in 0..40 {
            renderer.render(&mut target, &view, &items);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            if let Some(sh) = renderer.gi_results().get(&7)
                && sh.len() == 54
                && renderer.gi.as_ref().is_some_and(|g| g.settled(7))
            {
                found = Some(sh.clone());
                break;
            }
        }
        let Some(sh) = found else {
            unreachable!("read back")
        };
        let mut first = [0.0f32; light_probes::SH];
        first.copy_from_slice(&sh[..27]);
        let towards = light_probes::evaluate(&first, Vec3::NEG_Z);
        let away = light_probes::evaluate(&first, Vec3::Z);
        assert!(
            towards.x > towards.y * 2.0 && towards.x > away.x,
            "{towards} {away}"
        );
    }

    /// Two groups of realtime light probes of different sizes: each traced with its own
    /// count (the smaller one's doesn't leave the bigger one's last probes dark).
    #[test]
    fn realtime_light_probe_groups_keep_their_own_counts() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [16, 16]);
        let (mut view, items) = red_cube_view();
        view.gi = vec![
            GiProbes {
                key: 7,
                positions: Arc::new(vec![Vec3::new(0.0, 0.0, 1.2), Vec3::new(0.2, 0.0, 1.2)]),
            },
            GiProbes {
                key: 8,
                positions: Arc::new(vec![Vec3::new(0.0, 0.0, 1.5)]),
            },
        ];
        let mut found = None;
        for _ in 0..40 {
            renderer.render(&mut target, &view, &items);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            let gi = renderer.gi.as_ref();
            if let Some(sh) = renderer.gi_results().get(&7)
                && sh.len() == 54
                && gi.is_some_and(|g| g.settled(7) && g.settled(8))
            {
                found = Some(sh.clone());
                break;
            }
        }
        let Some(sh) = found else {
            unreachable!("read back")
        };
        let mut second = [0.0f32; light_probes::SH];
        second.copy_from_slice(&sh[27..]);
        let towards = light_probes::evaluate(&second, Vec3::NEG_Z);
        assert!(
            towards.x > 0.01,
            "the bigger group's second probe is lit: {towards}"
        );
    }

    /// The path traced view lights the red cube red and keeps averaging paths while nothing
    /// changes; a change starts it again.
    #[test]
    fn the_path_traced_view_averages_paths() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [32, 32]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.debug = DebugView::PathTraced;
        let mut look = |view: &View, items: &[DrawItem]| {
            renderer.render(&mut target, view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let c = (16 * 32 + 16) * 4;
            (
                [img.rgba[c], img.rgba[c + 1], img.rgba[c + 2]],
                renderer.path.as_ref().map_or(0, |p| p.samples),
            )
        };
        let mut last = ([0; 3], 0);
        for _ in 0..8 {
            last = look(&view, &items);
        }
        assert_eq!(last.1, 8);
        assert!(last.0[0] > 60 && last.0[0] > last.0[1] * 3, "{:?}", last.0);
        items[0].model = Mat4::from_translation(Vec3::X * 0.1);
        assert_eq!(look(&view, &items).1, 1, "moved: started again");
    }

    /// Realtime probes' captures are let go once no view has had them for a while; those
    /// still seen are kept.
    #[test]
    fn captures_of_probes_gone_are_let_go() {
        use std::collections::HashMap;
        let mut captured: HashMap<String, u32> = HashMap::new();
        let mut seen: HashMap<String, u64> = HashMap::new();
        for k in ["gone", "kept"] {
            captured.insert(k.into(), 0);
            seen.insert(k.into(), 64);
        }
        seen.insert("kept".into(), 64 * 69);
        forget_unseen(&mut captured, &mut seen, 64 * 70 + 1);
        assert_eq!(captured.len(), 2, "only now and then");
        forget_unseen(&mut captured, &mut seen, 64 * 60);
        assert_eq!(captured.len(), 2, "not long enough");
        forget_unseen(&mut captured, &mut seen, 64 * 70);
        let mut keys: Vec<&String> = captured.keys().collect();
        keys.sort();
        assert_eq!(keys, ["kept"]);
    }

    /// FXAA smooths the stair steps of a nearly level edge (and a nearly upright one): many
    /// more pixels between the cube's red and the black behind it than without.
    #[test]
    fn fxaa_smooths_nearly_level_edges() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [96, 96]);
        let (mut view, mut items) = red_cube_view();
        view.post.tonemapper = Tonemapper::None;
        view.quality.msaa = 1;
        view.quality.render_scale = 1.0;
        view.lights.clear();
        view.environment.ambient_color = Vec3::ZERO;
        items[0].material = Arc::new(Material {
            key: "red glow".into(),
            shading: Shading::Unlit,
            base_color: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        });
        items[0].model = Mat4::from_rotation_z(0.06);
        let mut between = |aa| {
            view.quality.anti_aliasing = aa;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| (30..220).contains(&p[0]))
                .count()
        };
        let plain = between(AntiAliasing::None);
        let fxaa = between(AntiAliasing::Fxaa);
        // Its edges taken for upright (as they were) smooth about 20 pixels; about 100 now.
        assert!(fxaa > plain + 60, "plain {plain}, fxaa {fxaa}");
    }

    /// Two cameras side by side (split screen): the second draws into its half, the first's
    /// half kept, with or without an anti-aliasing pass.
    #[test]
    fn split_screen_cameras_keep_each_others_part() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 32]);
        let (mut view, items) = red_cube_view();
        view.post.tonemapper = Tonemapper::None;
        for aa in [AntiAliasing::None, AntiAliasing::Fxaa] {
            view.quality.anti_aliasing = aa;
            renderer.render_camera(&mut target, 0, &view, &items, [0.0, 0.0, 32.0, 32.0]);
            renderer.render_camera(&mut target, 1, &view, &items, [32.0, 0.0, 32.0, 32.0]);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let red = |x: usize| img.rgba[(16 * 64 + x) * 4];
            assert!(
                red(16) > 60,
                "{aa:?}: the first camera's cube kept: {}",
                red(16)
            );
            assert!(red(48) > 60, "{aa:?}: the second's drawn: {}", red(48));
        }
    }

    /// The path traced view sees through what's cut out where its picture is see-through (a
    /// card in front of the red cube), and keeps averaging its paths while a realtime probe
    /// captures every frame and another view (with other items) traces realtime global
    /// illumination: neither starts them again, nor builds its hierarchy again.
    #[test]
    fn the_path_traced_view_sees_through_cut_outs_and_keeps_its_paths() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [32, 32]);
        let mut other_target = Target::new(&device, [32, 32]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.debug = DebugView::PathTraced;
        // A blue card between the eye and the cube, see-through all over.
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let clear = umbara_assets::ImageData {
            width: 2,
            height: 2,
            rgba: [0, 0, 255, 0].repeat(4),
            bc: None,
            hdr: Vec::new(),
        };
        let mut card = items[0].clone();
        card.mesh_key = "builtin:plane".into();
        card.mesh = plane;
        card.id = 2;
        card.model = Mat4::from_translation(Vec3::Z * 1.5)
            * Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
            * Mat4::from_scale(Vec3::splat(0.2));
        card.material = Arc::new(Material {
            key: "clear card".into(),
            surface: Surface::Cutout,
            cutoff: 0.5,
            base_color: [0.0, 0.0, 1.0, 1.0],
            double_sided: true,
            base_map: Some(Texture {
                key: "clear".into(),
                image: Arc::new(clear),
                import: Default::default(),
            }),
            ..Default::default()
        });
        items.push(card);
        // The other view: elsewhere, with a cube more, its realtime global illumination traced.
        let mut other = view.clone();
        other.debug = DebugView::Lit;
        other.view = Mat4::from_translation(Vec3::new(1.0, 0.0, -4.0));
        other.realtime_gi = Some(RealtimeGi {
            spacing: 1.0,
            intensity: 1.0,
            keep: 0.9,
            update: true,
            bounds: None,
            per_pixel: false,
        });
        let mut more = items.clone();
        more[0].model = Mat4::from_translation(Vec3::new(0.0, -2.0, 0.0));
        more.push(items[0].clone());
        let frames = 80;
        let mut center = [0u8; 3];
        for n in 0..frames {
            view.probes = vec![Probe {
                image: None,
                realtime: Some(n),
                blend: 1.0,
                key: "every frame".into(),
                center: Vec3::new(0.0, 0.0, 2.0),
                half_size: Vec3::splat(5.0),
                box_projection: false,
                importance: 1.0,
                intensity: 1.0,
                culling_mask: u32::MAX,
            }];
            renderer.render_camera(&mut other_target, 0, &other, &more, [0.0, 0.0, 32.0, 32.0]);
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let c = (16 * 32 + 16) * 4;
            center = [img.rgba[c], img.rgba[c + 1], img.rgba[c + 2]];
        }
        let samples = renderer.path.as_ref().map_or(0, |p| p.samples);
        assert_eq!(u64::from(samples), frames, "never started again");
        // Each its own hierarchy: the path traced view's isn't built again (all of it, at
        // once) each time the other view's is.
        let sig = |b: &Option<pathtrace::GpuBvh>| b.as_ref().map(|b| b.signature);
        assert_eq!(sig(&renderer.path_bvh), Some(bvh::signature(&items)));
        assert_eq!(sig(&renderer.scene_bvh), Some(bvh::signature(&more)));
        assert!(
            center[0] > 60 && center[0] > center[2] * 3,
            "the cube through the card: {center:?}"
        );
    }

    /// The Wireframe view draws the cube's edges over black; Overdraw adds up its layers (a
    /// second cube behind the first: brighter where both are).
    #[test]
    fn wireframe_and_overdraw_views_show_edges_and_layers() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        let mut look = |view: &View, items: &[DrawItem]| {
            renderer.render(&mut target, view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        view.debug = DebugView::Wireframe;
        let wire = look(&view, &items);
        let lit = wire.chunks(4).filter(|p| p[2] > 100).count();
        assert!(lit > 40 && lit < 64 * 64 / 3, "edges: {lit} pixels");
        assert_eq!(&wire[..3], &[0, 0, 0], "black round them");
        view.debug = DebugView::Overdraw;
        let one = look(&view, &items);
        let center = (32 * 64 + 32) * 4;
        assert!(
            one[center] > 10 && one[center] > one[center + 2],
            "{:?}",
            &one[center..center + 3]
        );
        let mut behind = items[0].clone();
        behind.model = Mat4::from_translation(Vec3::new(0.0, 0.0, -1.5));
        behind.id = 7;
        items.push(behind);
        let two = look(&view, &items);
        assert!(
            two[center] > one[center] + 5,
            "{} -> {}",
            one[center],
            two[center]
        );
    }

    /// An area light facing the cube lights its front face, more the bigger it is, and
    /// nothing behind it.
    #[test]
    fn area_lights_light_what_is_in_front_of_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        let mut look = |view: &View| {
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba[(32 * 64 + 32) * 4]
        };
        let area = |size: f32, z: f32, towards: f32| Light {
            kind: LightKind::Area,
            position: Vec3::new(0.0, 0.0, z),
            direction: Vec3::new(0.0, 0.0, towards),
            color: Vec3::splat(2.0),
            range: 10.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::splat(size),
            layers: u8::MAX,
            cookie: None,
        };
        view.lights.clear();
        let unlit = look(&view);
        view.lights = vec![area(0.5, 2.0, -1.0)];
        let small = look(&view);
        view.lights = vec![area(2.0, 2.0, -1.0)];
        let big = look(&view);
        assert!(
            small > unlit + 5 && big > small + 10,
            "{unlit} {small} {big}"
        );
        // Facing away from the cube: nothing more.
        view.lights = vec![area(2.0, 2.0, 1.0)];
        let away = look(&view);
        assert_eq!(away, unlit);
    }

    /// A cookie white on its left half and black on its right: a rectangle close to the
    /// cube's face, a spot and a directional light each light the face's left and not its
    /// right; without it, both alike. A point light has none.
    #[test]
    fn lights_shine_through_their_cookies() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        let half = [
            255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255,
        ];
        view.cookies = vec![Texture {
            key: "half".into(),
            image: Arc::new(umbara_assets::mesh::ImageData {
                width: 4,
                height: 1,
                rgba: half.to_vec(),
                ..Default::default()
            }),
            import: Default::default(),
        }];
        // The face's red left and right of its middle.
        let mut look = |view: &View| {
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let at = |x: usize| i32::from(img.rgba[(32 * 64 + x) * 4]);
            (at(26), at(38))
        };
        let light = |kind: LightKind, z: f32| Light {
            kind,
            position: Vec3::new(0.0, 0.0, z),
            direction: Vec3::NEG_Z,
            color: Vec3::splat(if kind == LightKind::Directional {
                1.5
            } else {
                3.0
            }),
            range: 10.0,
            inner_cos: 0.9,
            outer_cos: 0.85,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::splat(2.0),
            layers: u8::MAX,
            cookie: None,
        };
        let cookie = Some(LightCookie {
            index: 0,
            size: glam::Vec2::ONE,
        });
        for (kind, z) in [
            (LightKind::Area, 0.7),
            (LightKind::Spot, 2.0),
            (LightKind::Directional, 0.0),
        ] {
            let mut l = light(kind, z);
            view.lights = vec![l];
            let (left, right) = look(&view);
            assert!(
                left > 20 && (left - right).abs() < 12,
                "{kind:?} plain: {left} {right}"
            );
            l.cookie = cookie;
            view.lights = vec![l];
            let (left, right) = look(&view);
            assert!(
                left > right + 30,
                "{kind:?} through its cookie: {left} {right}"
            );
        }
        let mut point = light(LightKind::Point, 1.5);
        view.lights = vec![point];
        let plain = look(&view);
        point.cookie = cookie;
        view.lights = vec![point];
        assert_eq!(look(&view), plain, "a point light shines without");
    }

    /// A disc lights as much as its area: a disc as wide as a square, far off, a quarter of
    /// π of the square's light; facing away, none.
    #[test]
    fn disc_lights_light_by_their_area() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        let mut look = |view: &View| {
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            f32::from(img.rgba[(32 * 64 + 32) * 4])
        };
        let light = |kind: LightKind, towards: f32| Light {
            kind,
            position: Vec3::new(0.0, 0.0, 5.0),
            direction: Vec3::new(0.0, 0.0, towards),
            color: Vec3::splat(6.0),
            range: 20.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::splat(1.5),
            layers: u8::MAX,
            cookie: None,
        };
        view.lights.clear();
        let unlit = look(&view);
        view.lights = vec![light(LightKind::Area, -1.0)];
        let square = look(&view) - unlit;
        view.lights = vec![light(LightKind::Disc, -1.0)];
        let disc = look(&view) - unlit;
        let ratio = disc / square.max(1.0);
        assert!(
            square > 40.0 && (0.65..0.92).contains(&ratio),
            "square {square}, disc {disc}: {ratio}"
        );
        view.lights = vec![light(LightKind::Disc, 1.0)];
        assert_eq!(look(&view), unlit);
    }

    /// A tube shines all round with a point light's light spread along it: a very short one
    /// is the point light, a long one lights the middle of what faces it less (its light
    /// further off), and one behind the cube's face lights it no more.
    #[test]
    fn tube_lights_spread_a_point_lights_light_along_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        let mut look = |view: &View| {
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            f32::from(img.rgba[(32 * 64 + 32) * 4])
        };
        let light = |kind: LightKind, z: f32, length: f32| Light {
            kind,
            position: Vec3::new(0.0, 0.0, z),
            direction: Vec3::NEG_Z,
            color: Vec3::splat(4.0),
            range: 20.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::new(length, 0.02),
            layers: u8::MAX,
            cookie: None,
        };
        view.lights.clear();
        let unlit = look(&view);
        view.lights = vec![light(LightKind::Point, 2.0, 0.0)];
        let point = look(&view);
        view.lights = vec![light(LightKind::Tube, 2.0, 0.01)];
        let short = look(&view);
        view.lights = vec![light(LightKind::Tube, 2.0, 4.0)];
        let long = look(&view);
        assert!(
            point > unlit + 40.0 && (short - point).abs() <= 4.0,
            "{unlit} {point} {short}"
        );
        assert!(long < short - 10.0 && long > unlit + 10.0, "{short} {long}");
        // Behind the cube's front face (inside it): nothing on that face.
        view.lights = vec![light(LightKind::Tube, -0.2, 0.5)];
        assert_eq!(look(&view), unlit);
    }

    /// An area light above the cube, edge on to its front face, doesn't blow out a shader's
    /// own half-Lambert light() there (its light isn't divided by nearly nothing).
    #[test]
    fn area_lights_stay_in_bounds_for_shaders_own_light() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        items[0].material = custom_material(
            "half lambert",
            r#"shader "H" { lighting: lit }
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    s.albedo = vec3<f32>(1.0, 0.0, 0.0);
    return s;
}
fn light(in: LightInput) -> vec3<f32> {
    return in.albedo * in.color * (dot(in.normal, in.direction) * 0.5 + 0.5);
}
fn ambient(in: AmbientInput) -> vec3<f32> {
    return vec3<f32>(0.0);
}"#,
            Surface::Opaque,
        );
        view.lights = vec![Light {
            kind: LightKind::Area,
            position: Vec3::new(0.0, 3.0, 0.5),
            direction: Vec3::NEG_Y,
            color: Vec3::splat(2.0),
            range: 10.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::splat(2.0),
            layers: u8::MAX,
            cookie: None,
        }];
        renderer.render(&mut target, &view, &items);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let red = img.rgba[(32 * 64 + 32) * 4];
        assert!(red < 60, "edge on, barely lit: {red}");
    }

    /// An area light with shadows: the cube's shadow on the floor where its light falls
    /// (soft, as the rectangle is big); without, the floor there is lit.
    #[test]
    fn area_lights_cast_shadows() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [96, 96]);
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 3.0, 4.0);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        view.eye = eye;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.shadow_resolution = 1024;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(10.0, 0.1, 10.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 8;
        floor.material = Arc::new(Material {
            key: "white floor".into(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            specular_highlights: false,
            reflections: false,
            ..Default::default()
        });
        let scene = [items[0].clone(), floor];
        let mut shade = |shadow: Option<LightShadow>| -> Vec<u8> {
            view.lights = vec![Light {
                kind: LightKind::Area,
                position: Vec3::new(-2.0, 3.0, 0.0),
                direction: Vec3::new(2.0, -3.0, 0.0).normalize(),
                color: Vec3::splat(30.0),
                range: 20.0,
                inner_cos: 1.0,
                outer_cos: 1.0,
                shadow,
                right: Vec3::Z,
                size: glam::Vec2::splat(1.0),
                layers: u8::MAX,
                cookie: None,
            }];
            renderer.render(&mut target, &view, &scene);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let lit = shade(None);
        let shadowed = shade(Some(LightShadow {
            filter: ShadowFilter::Pcss,
            strength: 1.0,
            bias: 0.02,
            normal_bias: 0.02,
            size: 0.25,
            contact: 0.0,
        }));
        // The floor (green: the cube is red), and where it's darker with shadows.
        let floor_px: Vec<usize> = (0..lit.len() / 4).filter(|i| lit[i * 4 + 1] > 20).collect();
        let dark = floor_px
            .iter()
            .filter(|&&i| u32::from(shadowed[i * 4 + 1]) * 2 < u32::from(lit[i * 4 + 1]))
            .count();
        let same = floor_px
            .iter()
            .filter(|&&i| shadowed[i * 4 + 1].abs_diff(lit[i * 4 + 1]) <= 3)
            .count();
        assert!(
            dark > 40 && same > floor_px.len() / 2,
            "a shadow on the floor, the rest as lit ({dark} dark, {same} the same of {})",
            floor_px.len()
        );
    }

    /// Discs, tubes, pyramids and boxes cast the cube's shadow on the floor (a box's
    /// straight down its beam), the rest of the floor as lit without.
    #[test]
    fn every_light_shape_casts_shadows() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [96, 96]);
        let (mut view, items) = red_cube_view();
        let eye = Vec3::new(0.0, 3.0, 4.0);
        view.view = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        view.eye = eye;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.shadow_resolution = 1024;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        let mut floor = items[0].clone();
        floor.model = Mat4::from_scale_rotation_translation(
            Vec3::new(10.0, 0.1, 10.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, -0.55, 0.0),
        );
        floor.id = 8;
        floor.material = Arc::new(Material {
            key: "white floor".into(),
            base_color: [1.0, 1.0, 1.0, 1.0],
            specular_highlights: false,
            reflections: false,
            ..Default::default()
        });
        let scene = [items[0].clone(), floor];
        for (kind, color, size) in [
            (LightKind::Disc, 30.0, glam::Vec2::splat(1.0)),
            (LightKind::Tube, 60.0, glam::Vec2::new(1.0, 0.05)),
            (LightKind::Pyramid, 60.0, glam::Vec2::splat(1.0)),
            (LightKind::Box, 3.0, glam::Vec2::splat(4.0)),
        ] {
            let mut shade = |shadow: Option<LightShadow>| -> Vec<u8> {
                view.lights = vec![Light {
                    kind,
                    position: Vec3::new(-2.0, 3.0, 0.0),
                    direction: Vec3::new(2.0, -3.0, 0.0).normalize(),
                    color: Vec3::splat(color),
                    range: 20.0,
                    inner_cos: 0.7,
                    outer_cos: 0.7,
                    shadow,
                    right: Vec3::Z,
                    size,
                    layers: u8::MAX,
                    cookie: None,
                }];
                renderer.render(&mut target, &view, &scene);
                let Some(img) = renderer.read_pixels(&target) else {
                    unreachable!()
                };
                img.rgba
            };
            let lit = shade(None);
            let shadowed = shade(Some(LightShadow {
                filter: ShadowFilter::Pcss,
                strength: 1.0,
                bias: 0.02,
                normal_bias: 0.02,
                size: 0.1,
                contact: 0.0,
            }));
            let floor_px: Vec<usize> = (0..lit.len() / 4).filter(|i| lit[i * 4 + 1] > 20).collect();
            let dark = floor_px
                .iter()
                .filter(|&&i| u32::from(shadowed[i * 4 + 1]) * 2 < u32::from(lit[i * 4 + 1]))
                .count();
            let same = floor_px
                .iter()
                .filter(|&&i| shadowed[i * 4 + 1].abs_diff(lit[i * 4 + 1]) <= 3)
                .count();
            assert!(
                dark > 40 && same > floor_px.len() / 2,
                "{kind:?}: a shadow on the floor, the rest as lit ({dark} dark, {same} the \
                 same of {})",
                floor_px.len()
            );
        }
    }

    /// A box light lights what's inside its box and nothing outside it (aside, past its
    /// depth), as brightly however far along it; a pyramid's beam is a rectangle, wider
    /// across as its size is wider.
    #[test]
    fn box_and_pyramid_lights_light_within_their_beams() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        let mut look = |view: &View| {
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba[(32 * 64 + 32) * 4]
        };
        let light = |kind: LightKind, at: Vec3, range: f32, size: glam::Vec2| Light {
            kind,
            position: at,
            direction: Vec3::NEG_Z,
            color: Vec3::splat(1.5),
            range,
            inner_cos: 10f32.to_radians().cos(),
            outer_cos: 10f32.to_radians().cos(),
            shadow: None,
            right: Vec3::X,
            size,
            layers: u8::MAX,
            cookie: None,
        };
        view.lights.clear();
        let unlit = look(&view);
        let small = glam::Vec2::splat(0.2);
        let mut shine = |l: Light| {
            view.lights = vec![l];
            look(&view)
        };
        let near = shine(light(LightKind::Box, Vec3::new(0.0, 0.0, 2.0), 5.0, small));
        let far = shine(light(LightKind::Box, Vec3::new(0.0, 0.0, 4.0), 5.0, small));
        let aside = shine(light(LightKind::Box, Vec3::new(0.5, 0.0, 2.0), 5.0, small));
        let short = shine(light(LightKind::Box, Vec3::new(0.0, 0.0, 2.0), 1.0, small));
        assert!(
            near > unlit + 60 && near.abs_diff(far) <= 2,
            "{unlit} {near} {far}"
        );
        assert_eq!((aside, short), (unlit, unlit));
        let square = glam::Vec2::ONE;
        let wide = glam::Vec2::new(3.0, 1.0);
        let at = Vec3::new(0.4, 0.0, 2.0);
        let centred = shine(light(
            LightKind::Pyramid,
            Vec3::new(0.0, 0.0, 2.0),
            20.0,
            square,
        ));
        let off = shine(light(LightKind::Pyramid, at, 20.0, square));
        let widened = shine(light(LightKind::Pyramid, at, 20.0, wide));
        assert!(centred > unlit + 40, "{unlit} {centred}");
        assert_eq!(off, unlit);
        assert!(widened > unlit + 40, "{unlit} {widened}");
    }

    /// Skin under an area light just past edge on to it (its middle a little behind the
    /// surface, most of it below its horizon) isn't lit as if square on: its light toward
    /// its middle comes divided by how square on, which wrapped past the edge would flare.
    #[test]
    fn area_lights_keep_skins_edge_dark() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.environment.ambient_color = Vec3::ZERO;
        view.lights = vec![Light {
            kind: LightKind::Area,
            position: Vec3::new(0.0, 3.0, 0.4),
            direction: Vec3::NEG_Y,
            color: Vec3::splat(2.0),
            range: 10.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::splat(2.0),
            layers: u8::MAX,
            cookie: None,
        }];
        let mut look = |view: &View, items: &[DrawItem]| {
            renderer.render(&mut target, view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba[(32 * 64 + 32) * 4]
        };
        let plain = look(&view, &items);
        items[0].material = Arc::new(Material {
            key: "red skin".into(),
            base_color: [1.0, 0.0, 0.0, 1.0],
            smoothness: 0.2,
            subsurface: Some(Subsurface {
                color: [1.0, 0.3, 0.2],
                spread: 1.0,
                thickness: 1.0,
            }),
            ..Default::default()
        });
        let skin = look(&view, &items);
        view.quality.subsurface = true;
        let spread = look(&view, &items);
        assert!(
            skin <= plain.saturating_add(40) && spread <= plain.saturating_add(40),
            "edge on: {plain} plain, {skin} skin, {spread} spread across the screen"
        );
    }

    /// A flat mirror under a red cube shows it: the floor's pixels turn red where the cube is
    /// reflected, and stay as they were without the reflection; what's under the mirror
    /// isn't in it.
    #[test]
    fn planar_reflections_show_what_is_above_the_mirror() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (_, items) = red_cube_view();
        let eye = Vec3::new(0.0, 1.0, 4.0);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::new(0.0, 0.0, 0.0), Vec3::Y);
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(look, proj, false, 0.1, 100.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::splat(0.5);
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.post.tonemapper = Tonemapper::None;
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut cube = items[0].clone();
        cube.model = Mat4::from_translation(Vec3::new(0.0, 0.6, 0.0));
        cube.id = 1;
        let mut floor = items[0].clone();
        floor.mesh_key = "builtin:plane".into();
        floor.mesh = plane;
        floor.model = Mat4::from_scale(Vec3::splat(0.5));
        floor.id = 2;
        floor.material = Arc::new(Material {
            key: "mirror".into(),
            base_color: [1.0; 4],
            metallic: 1.0,
            smoothness: 1.0,
            ..Default::default()
        });
        // Something under the floor, which the mirror mustn't show.
        let mut under = cube.clone();
        under.model = Mat4::from_translation(Vec3::new(0.0, -2.0, 0.0));
        under.id = 3;
        let all = [cube, floor, under];
        let mut red = |view: &View| {
            renderer.render(&mut target, view, &all);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            // The lower half: the floor (and the cube's reflection).
            img.rgba[64 * 4 * 44..]
                .chunks(4)
                .map(|p| i64::from(p[0]) - i64::from(p[1]))
                .sum::<i64>()
        };
        let plain = red(&view);
        let mut mirrored = view.mirrored(Vec3::ZERO, Vec3::Y, 0.0);
        mirrored.clip_plane = Vec4::new(0.0, 1.0, 0.0, 0.0);
        view.planar = Some(Box::new(PlanarView {
            view: mirrored,
            mirror: 2,
            intensity: 1.0,
            scale: 1.0,
            blur: 0.0,
        }));
        let reflected = red(&view);
        assert!(reflected > plain + 2000, "{plain} -> {reflected}");
        // Blurred (softer the higher above the floor what it shows): the cube still there,
        // spread out.
        if let Some(p) = view.planar.as_mut() {
            p.blur = 0.5;
        }
        let soft = red(&view);
        assert!(
            soft > plain + 1000 && soft != reflected,
            "{plain} -> {reflected} -> {soft}"
        );
        if let Some(p) = view.planar.as_mut() {
            p.blur = 0.0;
        }
        // Its view leaves out what's under the mirror.
        let m = view.mirrored(Vec3::ZERO, Vec3::Y, 0.0);
        assert!(
            m.clip_plane.y > 0.99 && m.clip_plane.w.abs() < 1e-6,
            "{}",
            m.clip_plane
        );
        assert!(
            m.eye.distance(Vec3::new(0.0, -1.0, 4.0)) < 1e-4,
            "{}",
            m.eye
        );
    }

    /// Order-independent transparency: two see-through cubes in the same place blend the
    /// same whichever is drawn first (sorting can't tell them apart), and both show.
    #[test]
    fn order_independent_transparency_blends_in_any_order() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        view.quality.oit = true;
        let glass = |key: &str, color: [f32; 4], id: u32| {
            let mut it = items[0].clone();
            it.material = Arc::new(Material {
                key: key.into(),
                base_color: color,
                surface: Surface::Transparent,
                ..Default::default()
            });
            it.id = id;
            it
        };
        let red = glass("red glass", [1.0, 0.0, 0.0, 0.5], 1);
        let green = glass("green glass", [0.0, 1.0, 0.0, 0.5], 2);
        let mut look = |items: &[DrawItem]| {
            renderer.render(&mut target, &view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            img.rgba
        };
        let a = look(&[red.clone(), green.clone()]);
        let b = look(&[green, red]);
        assert_eq!(a, b, "the same in either order");
        let c = (32 * 64 + 32) * 4;
        assert!(a[c] > 20 && a[c + 1] > 20, "both show: {:?}", &a[c..c + 3]);
    }

    /// Each edge of a mesh's triangles once: a quad's two triangles share their diagonal.
    #[test]
    fn edges_are_listed_once() {
        assert_eq!(
            cache::edge_lines(&[0, 1, 2, 0, 2, 3]),
            vec![0, 1, 1, 2, 2, 0, 2, 3, 3, 0]
        );
    }

    /// The debug views show one part of the colour: the red cube's albedo is red, its front
    /// face's normal (towards the camera, +Z) is light blue, its roughness (smoothness 0.2)
    /// a light grey, its metallic black, and lighting alone grey.
    #[test]
    fn debug_views_show_one_part_of_the_colour() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.tonemapper = Tonemapper::None;
        let mut look = |view: &View| {
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let i = (32 * 64 + 32) * 4;
            [
                i32::from(img.rgba[i]),
                i32::from(img.rgba[i + 1]),
                i32::from(img.rgba[i + 2]),
            ]
        };
        let near = |a: [i32; 3], b: [i32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 6);
        let lit = look(&view);
        view.debug = DebugView::Albedo;
        let albedo = look(&view);
        assert!(near(albedo, [255, 0, 0]), "{albedo:?}");
        view.debug = DebugView::Normals;
        let normals = look(&view);
        assert!(near(normals, [128, 128, 255]), "{normals:?}");
        view.debug = DebugView::Roughness;
        let rough = look(&view);
        assert!(near(rough, [204, 204, 204]), "{rough:?}");
        view.debug = DebugView::Metallic;
        let metal = look(&view);
        assert!(near(metal, [0, 0, 0]), "{metal:?}");
        view.debug = DebugView::AmbientOcclusion;
        let ao = look(&view);
        assert!(near(ao, [255, 255, 255]), "{ao:?}");
        view.debug = DebugView::LightingOnly;
        let light = look(&view);
        assert!(
            light[0] > 20 && light[0] == light[1] && light[1] == light[2],
            "{light:?}"
        );
        // Back to lit: as before.
        view.debug = DebugView::Lit;
        assert_eq!(look(&view), lit);
    }

    /// Colour grading: the channel mixer turns red into green, gain darkens, an inverted
    /// curve turns black into white, and a saturation curve at 0 turns colours grey.
    #[test]
    fn colour_grading_mixes_channels_and_follows_its_curves() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        let mut look = |view: &View| {
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let at = |x: usize, y: usize| {
                let i = (y * 64 + x) * 4;
                [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
            };
            // The cube, and a corner (black background).
            (at(32, 32), at(2, 2))
        };
        let (red, _) = look(&view);
        assert!(red[0] > 150 && red[1] < 60, "{red:?}");
        let samples = 256;
        let table = |master: &dyn Fn(f32) -> f32, sat: f32| -> Vec<[f32; 4]> {
            let mut t: Vec<[f32; 4]> = (0..samples)
                .map(|i| {
                    let x = i as f32 / (samples - 1) as f32;
                    let m = master(x);
                    [m, x, x, x]
                })
                .collect();
            t.extend((0..samples).map(|_| [0.5, sat, 0.5, 0.0]));
            t
        };
        view.post.grading = Some(Grading {
            mixer: [Vec3::Y, Vec3::X, Vec3::Z],
            ..Default::default()
        });
        let (mixed, _) = look(&view);
        assert!(mixed[1] > 150 && mixed[0] < 60, "red into green: {mixed:?}");
        view.post.grading = Some(Grading {
            gain: Vec3::splat(0.5),
            ..Default::default()
        });
        let (darker, _) = look(&view);
        assert!(darker[0] + 20 < red[0], "gain: {red:?} -> {darker:?}");
        view.post.grading = Some(Grading {
            curves: Some(Arc::new(table(&|x| 1.0 - x, 0.5))),
            ..Default::default()
        });
        let (_, corner) = look(&view);
        assert!(
            corner.iter().all(|&c| c > 200),
            "black inverted: {corner:?}"
        );
        view.post.grading = Some(Grading {
            curves: Some(Arc::new(table(&|x| x, 0.0))),
            ..Default::default()
        });
        let (grey, _) = look(&view);
        let spread =
            grey.iter().max().copied().unwrap_or(0) - grey.iter().min().copied().unwrap_or(0);
        assert!(spread < 8, "no saturation: {grey:?}");
    }

    /// As a lens: a wide aperture blurs what's far from the focus; a narrow one keeps it
    /// sharper; focused on it, sharp.
    #[test]
    fn a_physical_lens_blurs_by_its_aperture() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [256, 256]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        let mut red_at = |view: &View, x: usize| {
            for _ in 0..2 {
                renderer.render(&mut target, view, &items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            u32::from(img.rgba[(128 * 256 + x) * 4])
        };
        // Just inside the cube's left edge: blurred, the black around it comes in.
        let x = (0..128).rev().find(|&x| red_at(&view, x) < 4).unwrap_or(0) + 3;
        let sharp = red_at(&view, x);
        view.post.dof_physical = true;
        view.post.dof_radius = 64.0;
        view.post.dof_focal_length = 85.0;
        // Focused nearer than the cube: it and what's behind it out of focus.
        view.post.dof_focus_distance = 1.0;
        view.post.dof_aperture = 1.4;
        let wide = red_at(&view, x);
        view.post.dof_aperture = 16.0;
        let narrow = red_at(&view, x);
        view.post.dof_aperture = 1.4;
        view.post.dof_focus_distance = 2.5;
        let focused = red_at(&view, x);
        assert!(wide + 10 < narrow, "f/1.4 {wide}, f/16 {narrow}");
        assert!(narrow <= sharp, "{sharp} {narrow}");
        assert!(focused > wide + 10, "focused {focused}, blurred {wide}");
        assert!(focused + 6 >= sharp, "focused {focused}, sharp {sharp}");
    }

    #[test]
    fn volumetric_fog_lights_the_air_and_veils_what_is_far() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        let mut look = |density: f32| {
            view.post.fog_density = density;
            view.post.fog_distance = 30.0;
            view.post.fog_falloff = 0.0;
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            // A corner (nothing there) and the middle (the cube).
            let at = |x: usize, y: usize| img.rgba[(y * 64 + x) * 4..(y * 64 + x) * 4 + 3].to_vec();
            (at(2, 2), at(32, 32))
        };
        let (empty, cube) = look(0.0);
        let (empty_fog, cube_fog) = look(0.3);
        let sum = |c: &[u8]| c.iter().map(|&v| u32::from(v)).sum::<u32>();
        assert!(
            sum(&empty_fog) > sum(&empty) + 20,
            "lit air: {empty:?} -> {empty_fog:?}"
        );
        assert!(
            cube_fog[0] < cube[0],
            "the cube veiled: {cube:?} -> {cube_fog:?}"
        );
        // None: the image as it was.
        assert_eq!(look(0.0), (empty, cube));
    }

    #[test]
    fn volumetric_fog_is_dark_in_shadow() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.lights[0].direction = Vec3::NEG_Y;
        view.lights[0].shadow = Some(LightShadow {
            filter: ShadowFilter::Hard,
            strength: 1.0,
            bias: 0.02,
            normal_bias: 0.02,
            size: 0.0,
            contact: 0.0,
        });
        view.post.fog_density = 0.2;
        view.post.fog_distance = 12.0;
        view.post.fog_falloff = 0.0;
        view.post.fog_ambient = 0.0;
        // A roof high above, between the sun and the air the camera looks through low down.
        let mut roof = items[0].clone();
        roof.model = Mat4::from_scale_rotation_translation(
            Vec3::new(40.0, 0.2, 40.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, 4.0, 0.0),
        );
        roof.id = 9;
        // A few frames of each: the fog's grid carries last frame's light over.
        let mut low_air = |view: &View, items: &[DrawItem]| -> u32 {
            for _ in 0..30 {
                renderer.render(&mut target, view, items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let i = (60 * 64 + 4) * 4;
            img.rgba[i..i + 3].iter().map(|&v| u32::from(v)).sum()
        };
        let roofed_items = [items[0].clone(), roof];
        let open = low_air(&view, &items);
        let roofed = low_air(&view, &roofed_items);
        assert!(open > roofed + 30, "sunlit air {open}, shaded {roofed}");
        // A faint fill light with no shadows listed before the sun: the sun's cascades are
        // still the ones its shadow is read from.
        let sun = view.lights[0];
        let mut fill = sun;
        fill.shadow = None;
        fill.color = Vec3::splat(0.01);
        view.lights = vec![fill, sun];
        let filled = low_air(&view, &roofed_items);
        assert!(
            open > filled + 30,
            "sunlit air {open}, shaded with a fill {filled}"
        );
        // A shadow of no strength veils nothing.
        if let Some(s) = view.lights[1].shadow.as_mut() {
            s.strength = 0.0;
        }
        let weak = low_air(&view, &roofed_items);
        assert!(weak > filled + 30, "no shadow {weak}, shaded {filled}");
    }

    /// A view of fog in the dark (no sun, no sky light) round a point light in front of the
    /// camera, `frames` frames of it: the image's pixels (rgb).
    fn fog_round_a_lamp(
        renderer: &mut Renderer,
        target: &mut Target,
        lamp: Vec3,
        local_lights: f32,
        frames: usize,
        cut: bool,
    ) -> Vec<u8> {
        let (mut view, _) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        view.lights = vec![Light {
            kind: LightKind::Point,
            position: lamp,
            direction: Vec3::NEG_Z,
            color: Vec3::splat(4.0),
            range: 3.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: None,
            layers: u8::MAX,
            cookie: None,
        }];
        view.post.fog_density = 0.3;
        view.post.fog_distance = 20.0;
        view.post.fog_falloff = 0.0;
        view.post.fog_ambient = 0.0;
        view.post.fog_local_lights = local_lights;
        for i in 0..frames {
            view.cut = cut && i == 0;
            renderer.render(target, &view, &[]);
        }
        let Some(img) = renderer.read_pixels(target) else {
            unreachable!()
        };
        img.rgba.chunks(4).flat_map(|p| p[..3].to_vec()).collect()
    }

    /// The brightness (r + g + b) of pixel `x, y` of a 64-wide image from `fog_round_a_lamp`.
    fn lit(rgb: &[u8], x: usize, y: usize) -> u32 {
        let i = (y * 64 + x) * 3;
        rgb[i..i + 3].iter().map(|&v| u32::from(v)).sum()
    }

    /// A point light in fog lights the air round it: bright where the view passes near it,
    /// dark far from it, and dark with the fog's Local Lights at 0.
    #[test]
    fn volumetric_fog_is_lit_by_point_lights() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let lamp = Vec3::ZERO;
        let on = fog_round_a_lamp(&mut renderer, &mut target, lamp, 1.0, 8, true);
        let off = fog_round_a_lamp(&mut renderer, &mut target, lamp, 0.0, 8, true);
        let (middle, corner) = (lit(&on, 32, 32), lit(&on, 2, 2));
        assert!(middle > 120, "lit round the lamp: {middle}");
        assert!(middle > corner + 80, "middle {middle}, corner {corner}");
        assert!(lit(&off, 32, 32) < 10, "unlit: {}", lit(&off, 32, 32));
    }

    /// Fog's light settles over frames: two views drawn as many frames alike come out alike,
    /// and frames on the image as a whole barely changes. It follows a light that moves only
    /// over frames (last frame's grid carried over), and a cut starts afresh (nothing of the
    /// old light left).
    #[test]
    fn volumetric_fog_settles_and_a_cut_starts_afresh() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let left = Vec3::new(-1.2, 0.0, 0.0);
        let right = Vec3::new(1.2, 0.0, 0.0);
        let a = fog_round_a_lamp(&mut renderer, &mut target, left, 1.0, 30, false);
        {
            let mut again = Renderer::new(&device, &queue);
            let mut target = Target::new(&device, [64, 64]);
            let b = fog_round_a_lamp(&mut again, &mut target, left, 1.0, 30, false);
            let most = a
                .iter()
                .zip(&b)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap_or(0);
            assert!(most <= 1, "alike: {most}");
        }
        let total = |rgb: &[u8]| rgb.iter().map(|&v| f64::from(v)).sum::<f64>();
        let later = fog_round_a_lamp(&mut renderer, &mut target, left, 1.0, 30, false);
        let change = (total(&later) - total(&a)).abs() / total(&a);
        assert!(change < 0.03, "settled: {change}");
        // Where the light was (left of the middle) and where it went.
        let was = lit(&a, 14, 32);
        assert!(was > 120, "lit: {was}");
        let moved = fog_round_a_lamp(&mut renderer, &mut target, right, 1.0, 1, false);
        assert!(
            lit(&moved, 14, 32) > was / 2,
            "carried over: {}",
            lit(&moved, 14, 32)
        );
        fog_round_a_lamp(&mut renderer, &mut target, left, 1.0, 40, false);
        let cut = fog_round_a_lamp(&mut renderer, &mut target, right, 1.0, 1, true);
        assert!(
            lit(&cut, 14, 32) < was / 4,
            "after a cut: {}",
            lit(&cut, 14, 32)
        );
        assert!(lit(&cut, 50, 32) > 120, "lit anew: {}", lit(&cut, 50, 32));
    }

    /// Fog seen through an orthographic camera: its rays all alike, a wall facing it is as
    /// fogged at its corners as in its middle (marched from a point, the corners were further
    /// and lit at another angle).
    #[test]
    fn orthographic_volumetric_fog_is_even() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let (mut view, mut items) = red_cube_view();
        let lights = std::mem::take(&mut view.lights);
        let proj = glam::camera::rh::proj::directx::orthographic(-4.0, 4.0, -4.0, 4.0, 0.1, 100.0);
        view = View::new(
            Mat4::from_translation(-Vec3::new(0.0, 0.0, 3.0)),
            proj,
            true,
            0.1,
            100.0,
        );
        view.lights = lights;
        view.lights[0].direction = Vec3::NEG_Y;
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.post.fog_density = 0.3;
        view.post.fog_distance = 30.0;
        view.post.fog_falloff = 0.0;
        view.post.fog_ambient = 0.0;
        items[0].mesh = plane;
        items[0].mesh_key = "builtin:plane".into();
        items[0].model = Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
            * Mat4::from_scale(Vec3::splat(20.0));
        for _ in 0..8 {
            renderer.render(&mut target, &view, &items);
        }
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!()
        };
        let at = |x: usize, y: usize| -> i32 {
            let i = (y * 64 + x) * 4;
            img.rgba[i..i + 3].iter().map(|&v| i32::from(v)).sum()
        };
        let middle = at(32, 32);
        assert!(middle > 60, "fogged: {middle}");
        for (x, y) in [(1, 1), (62, 1), (1, 62), (62, 62)] {
            let corner = at(x, y);
            assert!(
                (middle - corner).abs() <= 8,
                "middle {middle}, corner {corner}"
            );
        }
    }

    #[test]
    fn decals_land_on_what_receives_them() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        // A white wall facing the camera, and a green decal on it.
        items[0].model = Mat4::from_scale(Vec3::new(4.0, 4.0, 0.1));
        items[0].material = Arc::new(Material {
            key: "white".into(),
            base_color: [1.0; 4],
            ..Default::default()
        });
        let decal = DecalDraw {
            world: Mat4::from_scale(Vec3::new(1.0, 1.0, 1.0)),
            color: [0.0, 1.0, 0.0, 1.0],
            texture: None,
        };
        let mut middle = |view: &View, items: &[DrawItem]| {
            renderer.render(&mut target, view, items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let i = (32 * 64 + 32) * 4;
            [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
        };
        let plain = middle(&view, &items);
        view.decals = vec![decal];
        let marked = middle(&view, &items);
        assert!(
            marked[0] + 30 < plain[0] && marked[1] >= marked[0] + 30,
            "green on the wall: {plain:?} -> {marked:?}"
        );
        // A wall that doesn't receive decals stays as it was.
        items[0].receive_decals = false;
        assert_eq!(middle(&view, &items), plain);
    }

    #[test]
    fn msaa_smooths_edges() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [96, 96]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        // Turned, so its edges slant across the pixels.
        items[0].model = Mat4::from_rotation_z(0.5) * items[0].model;
        // The pixels the edge only partly covers: between the black around and the face.
        let mut partial = |samples: u32, ssr: bool| -> usize {
            view.quality.msaa = samples;
            view.quality.ssr = ssr;
            view.post.ssr_intensity = if ssr { 1.0 } else { 0.0 };
            renderer.render(&mut target, &view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            let reds: Vec<u32> = img
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| u32::from(p[0]))
                .collect();
            let face = reds.iter().copied().max().unwrap_or(0);
            reds.iter()
                .filter(|&&r| r > face / 8 && r < face * 7 / 8)
                .count()
        };
        let hard = partial(1, false);
        let smooth = partial(4, false);
        assert!(
            smooth > hard * 3 + 20,
            "MSAA blends the edge: {hard} vs {smooth}"
        );
        // With reflections (the sky drawn after them), and at the counts that fall back.
        assert!(partial(4, true) > hard * 3 + 20);
        for n in [2, 8] {
            assert!(partial(n, false) > hard + 20, "{n}x");
        }
        // Off again: as it was.
        assert_eq!(partial(1, false), hard);
    }

    #[test]
    fn sharpening_crisps_soft_edges() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [256, 256]);
        let (mut view, items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        // A little out of focus: the cube's edge softened over a few pixels.
        view.post.dof_focus_distance = 20.0;
        view.post.dof_focus_range = 1.0;
        view.post.dof_radius = 6.0;
        view.post.dof_near_radius = 6.0;
        let mut row = |view: &View| {
            for _ in 0..2 {
                renderer.render(&mut target, view, &items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            (0..128)
                .map(|x| u32::from(img.rgba[(128 * 256 + x) * 4]))
                .collect::<Vec<u32>>()
        };
        let soft = row(&view);
        // Where the fade rounds into the cube's face (sharpening works on bends, not on
        // straight ramps, nor next to black, where it would ring): it should rise there.
        let bend =
            |x: usize| i64::from(soft[x - 1]) + i64::from(soft[x + 1]) - 2 * i64::from(soft[x]);
        let Some(x) = (1..127)
            .filter(|&x| (12..235).contains(&soft[x]) && soft[x - 1] >= 12)
            .min_by_key(|&x| bend(x))
        else {
            unreachable!("a soft edge: {soft:?}")
        };
        assert!(bend(x) < -2, "a bend at {x}: {soft:?}");
        view.post.sharpening = 1.0;
        let sharp = row(&view);
        assert!(
            sharp[x] >= soft[x] + 2,
            "brighter at {x}: {} → {} ({soft:?} {sharp:?})",
            soft[x],
            sharp[x]
        );
        // Flat away from the edge: as it was.
        assert_eq!(sharp[120], soft[120]);
        view.quality.anti_aliasing = AntiAliasing::Fxaa;
        let both = row(&view);
        assert!(
            both[x] >= soft[x] + 2,
            "after FXAA too: {} → {}",
            soft[x],
            both[x]
        );
    }

    /// A skinned mesh is posed by the GPU from its bones: drawn, picked and culled where they
    /// put it, and smeared by motion blur when its bones moved since last frame.
    #[test]
    fn skinned_meshes_are_posed_by_their_bones() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [128, 128]);
        let (mut view, mut items) = red_cube_view();
        view.quality.anti_aliasing = AntiAliasing::None;
        // Every vertex on joint 0, its top half also on joint 1 (which doesn't move).
        let mut mesh = (*items[0].mesh).clone();
        mesh.joints = vec![[0, 1, 0, 0]; mesh.positions.len()];
        mesh.weights = mesh
            .positions
            .iter()
            .map(|p| {
                if p[1] > 0.0 {
                    [0.5, 0.5, 0.0, 0.0]
                } else {
                    [1.0, 0.0, 0.0, 0.0]
                }
            })
            .collect();
        let mesh = Arc::new(mesh);
        let pose = |x: f32| {
            let bones = vec![
                Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
                Mat4::IDENTITY,
            ];
            let (min, max) = mesh.posed_bounds(&mesh.joint_bounds(), &bones);
            Skinning {
                prev: bones.clone(),
                bones,
                min,
                max,
            }
        };
        items[0].mesh = mesh.clone();
        items[0].mesh_key = "skinned".into();
        items[0].skin = Some(Arc::new(pose(1.0)));
        let mut red_at = |view: &View, items: &[DrawItem], x: usize, y: usize| {
            for _ in 0..2 {
                renderer.render(&mut target, view, items);
            }
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!()
            };
            u32::from(img.rgba[(y * 128 + x) * 4])
        };
        // The bottom went right, off the middle; the top half-way.
        assert!(
            red_at(&view, &items, 64, 80) < 4,
            "the bottom left the middle"
        );
        assert!(
            red_at(&view, &items, 100, 80) > 100,
            "the bottom is to the right"
        );
        assert!(
            red_at(&view, &items, 82, 50) > 100,
            "the top followed half-way"
        );
        let Some(b) = items[0].skin.as_ref().map(|s| (s.min, s.max)) else {
            unreachable!()
        };
        assert!(b.1.x > 1.4, "its bounds follow the pose: {b:?}");
        // Its bones were somewhere else last frame: smeared, as a moved object is.
        let x = (64..128)
            .find(|&x| red_at(&view, &items, x, 80) > 100)
            .unwrap_or(127)
            - 3;
        let sharp = red_at(&view, &items, x, 80);
        view.post.motion_blur = 1.0;
        let still = red_at(&view, &items, x, 80);
        let mut moved = pose(1.0);
        moved.prev = pose(0.6).bones;
        items[0].skin = Some(Arc::new(moved));
        let smeared = red_at(&view, &items, x, 80);
        assert!(
            still < sharp + 6,
            "still bones don't smear: {sharp} → {still}"
        );
        assert!(
            smeared > sharp + 10,
            "moved bones smear: {sharp} → {smeared}"
        );
        view.post.motion_blur = 0.0;
        assert_eq!(renderer.pick(&view, &items, [128, 128], [100, 80]), Some(7));
        assert_eq!(renderer.pick(&view, &items, [128, 128], [64, 80]), None);
    }

    /// With timestamp queries, a target tells how long the GPU took to draw into it.
    #[test]
    fn targets_tell_the_gpus_time() {
        let _gpu = gpu_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let need =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !adapter.features().contains(need) {
            return; // This GPU can't tell.
        }
        let Ok((device, queue)) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: need,
                ..Default::default()
            }))
        else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [64, 64]);
        let (view, items) = red_cube_view();
        for _ in 0..4 {
            renderer.begin_timing(&mut target);
            renderer.render(&mut target, &view, &items);
            renderer.end_timing(&mut target);
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(5)),
            });
        }
        let ms = target.gpu_ms();
        assert!(ms.is_some_and(|ms| ms > 0.0 && ms < 1000.0), "{ms:?}");
        // Each pass on its own, adding up to the whole.
        let passes = target.gpu_passes();
        let names: Vec<&str> = passes.iter().map(|p| p.0).collect();
        assert!(
            names.contains(&"Opaque") && names.contains(&"Post-processing"),
            "{names:?}"
        );
        let sum: f32 = passes.iter().map(|p| p.1).sum();
        assert!(
            ms.is_some_and(|ms| (sum - ms).abs() < 0.05 + ms * 0.01),
            "{sum} vs {ms:?}"
        );
    }

    /// A view only its HDR image is read from (a mirror's, a probe face's) stops there: no
    /// post-processing into the output, which nobody reads.
    #[test]
    fn views_read_in_hdr_skip_the_post_chain() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let (mut view, items) = red_cube_view();
        let red = |renderer: &mut Renderer, view: &View| {
            let mut target = Target::new(&device, [32, 32]);
            renderer.render(&mut target, view, &items);
            let Some(img) = renderer.read_pixels(&target) else {
                unreachable!("read");
            };
            let at = ((16 * 32 + 16) * 4) as usize;
            img.rgba[at]
        };
        assert!(red(&mut renderer, &view) > 100, "drawn whole");
        assert!(view.mirrored(Vec3::ZERO, Vec3::Y, 0.0).hdr_only);
        view.hdr_only = true;
        assert_eq!(red(&mut renderer, &view), 0, "left as it was");
    }

    #[test]
    fn srgb_round_trips() {
        for c in [0.0, 0.02, 0.5, 1.0] {
            assert!((linear_to_srgb(srgb_to_linear(c)) - c).abs() < 1e-5);
        }
    }

    #[test]
    fn the_frustum_keeps_what_is_in_front() {
        let (view, _) = red_cube_view();
        let planes = frustum_planes(view.view_proj());
        assert!(sphere_visible(
            &planes,
            &Bounds {
                center: Vec3::ZERO,
                radius: 1.0
            }
        ));
        assert!(!sphere_visible(
            &planes,
            &Bounds {
                center: Vec3::new(0.0, 0.0, 10.0),
                radius: 1.0
            }
        ));
        assert!(!sphere_visible(
            &planes,
            &Bounds {
                center: Vec3::new(500.0, 0.0, 0.0),
                radius: 1.0
            }
        ));
    }
}
