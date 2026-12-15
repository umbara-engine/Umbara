//! What the renderer is asked to draw: a [`View`] (a camera with its lights, sky, quality and
//! post-processing) and the [`DrawItem`]s in it. Plain data, built each frame by
//! `umbara_runtime::frame` for games and by the editor for its Scene view.

use std::sync::Arc;

use glam::{Mat4, Vec3, Vec4};
use umbara_assets::{ImageData, MeshData, TextureFilter, TextureImport, TextureWrap};

/// A texture as materials use it: its pixels, a key for the GPU cache, and how it's read.
#[derive(Clone, Debug)]
pub struct Texture {
    pub key: String,
    pub image: Arc<ImageData>,
    pub import: TextureImport,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shading {
    #[default]
    Standard,
    Unlit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Surface {
    #[default]
    Opaque,
    Cutout,
    Transparent,
    Fade,
    /// Added to what's behind it (brighter, never darker): fire, sparks, glows.
    Additive,
}

/// A material, resolved: colours in linear light, textures loaded.
#[derive(Clone, Debug)]
pub struct Material {
    /// Identifies it for the GPU cache (with the textures' keys).
    pub key: String,
    pub shading: Shading,
    pub surface: Surface,
    pub cutoff: f32,
    pub double_sided: bool,
    /// Double-sided: its back faces lit as facing the same way as its front (foliage), not
    /// away from it.
    pub same_back_faces: bool,
    /// Linear RGBA.
    pub base_color: [f32; 4],
    pub base_map: Option<Texture>,
    /// R metallic, G occlusion, A smoothness.
    pub mask_map: Option<Texture>,
    pub metallic: f32,
    pub smoothness: f32,
    pub occlusion: f32,
    pub normal_map: Option<Texture>,
    pub normal_scale: f32,
    /// Linear, intensity included.
    pub emission: [f32; 3],
    pub emission_map: Option<Texture>,
    pub tiling: [f32; 2],
    pub offset: [f32; 2],
    pub specular_highlights: bool,
    pub reflections: bool,
    /// Standard and Unlit: the mesh's vertex colours times the base colour (off: they're
    /// left out, as some exporters fill them with data that isn't a colour).
    pub vertex_colors: bool,
    /// Standard: its glow (emission) times the vertex colours too. Lines and trails drawn
    /// with a material of their own: an emissive one glows in each ribbon's colours.
    pub vertex_emission: bool,
    /// Standard: light goes in under the surface, comes out softened and tinted, and through
    /// where it's thin (skin, wax, leaves).
    pub subsurface: Option<Subsurface>,
    /// Standard: its optional layers (clearcoat, sheen, anisotropy, transmission, specular).
    pub layers: crate::Layers,
    /// Standard: R clearcoat, G clearcoat smoothness, B transmission, A thickness, each
    /// multiplying its layer's setting.
    pub layers_map: Option<Texture>,
    /// Drawn with a project shader (the fields above that it doesn't use are ignored).
    pub custom: Option<crate::custom::CustomMaterial>,
}

/// How light goes under a surface ([`Material::subsurface`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Subsurface {
    /// The colour it takes there, linear (skin: red).
    pub color: [f32; 3],
    /// How far it spreads, 0 to 1: how softly light turns to shadow.
    pub spread: f32,
    /// How much it stops from coming through from behind, 0 (a leaf) to 1 (none).
    pub thickness: f32,
}

impl Default for Material {
    fn default() -> Self {
        Material {
            key: "default".to_owned(),
            shading: Shading::Standard,
            surface: Surface::Opaque,
            cutoff: 0.5,
            double_sided: false,
            same_back_faces: false,
            base_color: [1.0; 4],
            base_map: None,
            mask_map: None,
            metallic: 0.0,
            smoothness: 0.5,
            occlusion: 1.0,
            normal_map: None,
            normal_scale: 1.0,
            emission: [0.0; 3],
            emission_map: None,
            tiling: [1.0, 1.0],
            offset: [0.0, 0.0],
            specular_highlights: true,
            reflections: true,
            vertex_colors: true,
            vertex_emission: false,
            subsurface: None,
            layers: crate::Layers::default(),
            layers_map: None,
            custom: None,
        }
    }
}

impl Material {
    /// Whether it's drawn after the opaque things, blended.
    /// Light may go in under it: Standard's Subsurface, or a project shader setting it.
    pub fn scatters(&self) -> bool {
        match &self.custom {
            Some(c) => c.scatters,
            None => self.subsurface.is_some() && self.shading == Shading::Standard,
        }
    }

    pub fn blended(&self) -> bool {
        matches!(
            self.surface,
            Surface::Transparent | Surface::Fade | Surface::Additive
        ) || self.transmits()
    }

    /// Light goes through it (Standard's Transmission): drawn after the opaque scene, which
    /// it shows through, in back-to-front order.
    pub fn transmits(&self) -> bool {
        self.shading == Shading::Standard && self.custom.is_none() && self.layers.transmits()
    }
}

/// One mesh to draw.
#[derive(Clone)]
pub struct DrawItem {
    /// Identifies the mesh for the GPU cache (its asset reference); shared, as items are
    /// copied every frame.
    pub mesh_key: Arc<str>,
    pub mesh: Arc<MeshData>,
    pub material: Arc<Material>,
    /// The light probes round it (see [`crate::light_probes`]): its ambient light instead of
    /// the sky's.
    pub light: Option<Arc<[f32; crate::light_probes::SH]>>,
    /// Where its lightmap is in the view's (scale xy, offset zw of its second texture
    /// coordinates): its ambient light from there instead.
    pub lightmap: Option<[f32; 4]>,
    pub model: Mat4,
    /// Where it was last frame, for motion vectors (the same as `model` if it didn't move).
    pub prev_model: Mat4,
    /// Linear RGBA, multiplying the material's colour.
    pub tint: [f32; 4],
    pub cast_shadows: bool,
    pub receive_shadows: bool,
    /// Decals land on it.
    pub receive_decals: bool,
    /// What the editor gets back when this is clicked (the entity's id); 0 for nothing.
    pub id: u32,
    /// A skinned mesh's pose, drawn by the GPU (`mesh` is its bind pose).
    pub skin: Option<Arc<Skinning>>,
    /// Only its shadow is drawn: occlusion culling says it can't be seen, but its shadow may
    /// fall where it can.
    pub shadow_only: bool,
    /// Its entity's layer (0 to 31): what a reflection probe's culling mask picks by.
    pub layer: u8,
    /// The light layers it's on (a bit each, of 8): lit only by lights on one of them, with
    /// [`Quality::light_layers`] on.
    pub light_layers: u8,
    /// Where it reads reflection probes (and was given its light probes' light), in the
    /// world: none, the centre of its bounds.
    pub probe_anchor: Option<Vec3>,
}

impl DrawItem {
    /// Its bounds in its own space: as posed, for a skinned mesh.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        match &self.skin {
            Some(s) => (s.min, s.max),
            None => (self.mesh.min, self.mesh.max),
        }
    }
}

/// A skinned mesh's pose: each joint's matrix from the bind pose to the mesh's space, now and
/// last frame (for motion vectors), and the bounds the pose covers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Skinning {
    pub bones: Vec<Mat4>,
    /// Last frame's (the same as `bones` if it didn't move).
    pub prev: Vec<Mat4>,
    pub min: Vec3,
    pub max: Vec3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LightKind {
    #[default]
    Directional,
    Point,
    Spot,
    /// A rectangle `size` big (along `right` and the up between it and `direction`),
    /// shining towards `direction`.
    Area,
    /// An ellipse as wide and high as `size` (as a rectangle's), shining towards `direction`;
    /// as bright as a rectangle.
    Disc,
    /// A tube `size.x` long along `right`, `size.y` thick, shining all round: as much light
    /// as a point light of its colour, spread along it.
    Tube,
    /// A spot light whose beam is a rectangle: `outer_cos` its half angle up, `size`'s width
    /// over height how much wider it is across (`right`). Hard-edged.
    Pyramid,
    /// Light along `direction` as a directional light's (no falloff), only within a box
    /// `size` wide and high and `range` deep in front of `position`. Hard-edged.
    Box,
}

impl LightKind {
    /// A rectangle, disc or tube: sized by `size`.
    pub fn is_area(self) -> bool {
        matches!(self, LightKind::Area | LightKind::Disc | LightKind::Tube)
    }

    /// Its number in the shaders' lights (`GpuLight`'s `direction.w`).
    pub fn gpu_kind(self) -> f32 {
        match self {
            LightKind::Directional => 0.0,
            LightKind::Point => 1.0,
            LightKind::Spot => 2.0,
            LightKind::Area => 3.0,
            LightKind::Disc => 4.0,
            LightKind::Tube => 5.0,
            LightKind::Pyramid => 6.0,
            LightKind::Box => 7.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShadowFilter {
    Hard,
    #[default]
    Soft,
    Pcss,
}

/// A light's shadows.
#[derive(Clone, Copy, Debug)]
pub struct LightShadow {
    pub filter: ShadowFilter,
    pub strength: f32,
    pub bias: f32,
    pub normal_bias: f32,
    /// Directional: angular size (radians); others: radius (meters).
    pub size: f32,
    /// Contact shadows' reach in meters (0: none); for the sun with the cascades.
    pub contact: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Light {
    pub kind: LightKind,
    pub position: Vec3,
    /// Where it shines (directional and spot).
    pub direction: Vec3,
    /// Linear colour × intensity.
    pub color: Vec3,
    pub range: f32,
    /// Spot cone: cosines of the inner and outer half angles.
    pub inner_cos: f32,
    pub outer_cos: f32,
    pub shadow: Option<LightShadow>,
    /// An area light's rectangle: its width's direction, and its width and height.
    pub right: Vec3,
    pub size: glam::Vec2,
    /// The light layers it lights (a bit each, of 8), with [`Quality::light_layers`] on: only
    /// surfaces on one of them, and only they cast its shadows.
    pub layers: u8,
    /// The picture it shines through, if any.
    pub cookie: Option<LightCookie>,
}

/// A light's cookie: the picture it shines through. Spot and pyramid lights project it
/// over their beam, rectangles and discs glow with it (their light as bright as the picture
/// is where it comes from), boxes cover their face with it and directional lights repeat it
/// across the world. Point and tube lights have none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightCookie {
    /// Which of the view's cookies ([`View::cookies`]; those past the 16th are left out).
    pub index: u16,
    /// A directional light's: the meters the picture covers before it repeats.
    pub size: glam::Vec2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SkyMode {
    #[default]
    Procedural,
    Gradient,
    Hdri,
    Color,
    /// Light scattered by the air (see `atmosphere`), with clouds if any.
    Physical,
}

/// Volumetric clouds over the physical sky.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clouds {
    /// How much of the sky they cover (0 to 1).
    pub coverage: f32,
    /// How thick they are (1: cumulus).
    pub density: f32,
    /// Their base's height and their layer's thickness, in meters.
    pub height: f32,
    pub thickness: f32,
    /// Where the wind takes them (meters a second, across X and Z).
    pub wind: glam::Vec2,
    /// How dark their shadows on the ground (0: none).
    pub shadows: f32,
}

impl Default for Clouds {
    fn default() -> Self {
        Clouds {
            coverage: 0.4,
            density: 1.0,
            height: 1500.0,
            thickness: 1500.0,
            wind: glam::Vec2::new(10.0, 3.0),
            shadows: 0.8,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AmbientMode {
    #[default]
    Sky,
    Gradient,
    Color,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FogMode {
    Linear,
    #[default]
    Exponential,
    ExponentialSquared,
}

/// The sky, ambient light, reflections and fog: a scene's lighting settings, resolved.
#[derive(Clone, Debug)]
pub struct Environment {
    pub sky: SkyMode,
    /// Linear colours.
    pub sky_tint: Vec3,
    pub ground: Vec3,
    pub atmosphere: f32,
    pub sun_size: f32,
    /// Physical: haze in the air (1: a clear day).
    pub haze: f32,
    /// Physical: clouds.
    pub clouds: Option<Clouds>,
    pub gradient_top: Vec3,
    pub gradient_horizon: Vec3,
    pub gradient_bottom: Vec3,
    pub hdri: Option<Texture>,
    /// Radians.
    pub hdri_rotation: f32,
    /// Linear multiplier.
    pub hdri_exposure: f32,
    pub sky_color: Vec3,
    pub ambient: AmbientMode,
    pub ambient_intensity: f32,
    pub ambient_color: Vec3,
    pub reflection_intensity: f32,
    pub fog: Option<Fog>,
    /// The sun, for the procedural sky: where its light goes, and its colour × intensity.
    pub sun: (Vec3, Vec3),
}

impl Default for Environment {
    fn default() -> Self {
        Environment {
            sky: SkyMode::Procedural,
            sky_tint: Vec3::splat(0.21),
            ground: Vec3::new(0.11, 0.1, 0.095),
            atmosphere: 1.0,
            sun_size: 0.04,
            haze: 1.0,
            clouds: None,
            gradient_top: Vec3::new(0.1, 0.21, 0.52),
            gradient_horizon: Vec3::new(0.52, 0.57, 0.64),
            gradient_bottom: Vec3::new(0.07, 0.068, 0.065),
            hdri: None,
            hdri_rotation: 0.0,
            hdri_exposure: 1.0,
            sky_color: Vec3::new(0.03, 0.07, 0.19),
            ambient: AmbientMode::Sky,
            ambient_intensity: 1.0,
            ambient_color: Vec3::splat(0.04),
            reflection_intensity: 1.0,
            fog: None,
            sun: (Vec3::new(-0.3, -1.0, -0.4).normalize(), Vec3::splat(1.0)),
        }
    }
}

impl Environment {
    /// A key that changes when what the sky looks like changes (the IBL is made again).
    pub(crate) fn sky_key(&self) -> String {
        let v = |v: Vec3| format!("{:.4},{:.4},{:.4}", v.x, v.y, v.z);
        format!(
            "{:?}|{}|{}|{:.3}|{:.3}|{:.3}|{:.3}|{}|{}|{}|{}@{:x}|{:.3}|{:.3}|{}|{}",
            self.sky,
            v(self.sky_tint),
            v(self.ground),
            self.atmosphere,
            self.sun_size,
            self.haze,
            // How overcast the captured sky is.
            self.clouds.map_or(0.0, |c| c.coverage * c.density.min(1.0)),
            v(self.gradient_top),
            v(self.gradient_horizon),
            v(self.gradient_bottom),
            self.hdri.as_ref().map_or("", |t| t.key.as_str()),
            // Its picture, which a reimport replaces under the same key.
            self.hdri
                .as_ref()
                .map_or(0, |t| std::sync::Arc::as_ptr(&t.image) as usize),
            self.hdri_rotation,
            self.hdri_exposure,
            v(self.sky_color),
            // The sun, in skies it lights (not the ambient light, which shaders apply over
            // the capture): in steps of about half a degree, so a sun that moves (a day going
            // by) captures the sky again now and then, not every frame.
            if matches!(self.sky, SkyMode::Procedural | SkyMode::Physical) {
                let step = |v: Vec3| {
                    let r = (v * 100.0).round();
                    format!("{},{},{}", r.x, r.y, r.z)
                };
                step(self.sun.0.normalize_or_zero()) + "|" + &step(self.sun.1)
            } else {
                String::new()
            },
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Fog {
    pub mode: FogMode,
    pub color: Vec3,
    pub density: f32,
    pub start: f32,
    pub end: f32,
}

/// What a view's image starts from.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Clear {
    #[default]
    Sky,
    Color(Vec3),
    /// Keep the colour of what was drawn before, clear the depth.
    DepthOnly,
    /// Keep both.
    Nothing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Upscaler {
    /// Nearest pixel: square blocks (a pixelated look).
    Point,
    #[default]
    Bilinear,
    DittoSr,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AntiAliasing {
    None,
    Fxaa,
    #[default]
    Smaa,
    Taa,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AmbientOcclusion {
    Off,
    Gtao,
    #[default]
    Cortao,
}

/// The project's graphics quality.
#[derive(Clone, Copy, Debug)]
pub struct Quality {
    pub render_scale: f32,
    pub upscaler: Upscaler,
    pub sharpness: f32,
    pub anti_aliasing: AntiAliasing,
    /// TAA: the earlier frames' share of each (0.5 to 0.97), and how far they may stray from
    /// the pixel's neighbourhood now (in its spread, 0.5 to 2).
    pub taa_history: f32,
    pub taa_clip: f32,
    pub ambient_occlusion: AmbientOcclusion,
    /// 0 low, 1 medium, 2 high.
    pub ambient_occlusion_quality: u32,
    /// Shadow map size (0: no shadows) and directional cascades.
    pub shadow_resolution: u32,
    pub shadow_cascades: u32,
    pub shadow_distance: f32,
    /// Where the cascades split: 0 evenly along the distance, 1 logarithmically.
    pub cascade_split: f32,
    /// Off: every shadow is hard.
    pub soft_shadows: bool,
    /// How wide soft shadows' edges are (1 as drawn by default).
    pub shadow_softness: f32,
    pub ssr: bool,
    /// Ray tracing: what asks to be traced through the scene (reflections) is; off, it falls
    /// back to the screen.
    pub ray_tracing: bool,
    /// With ray tracing on a GPU with ray-tracing hardware: the sun's shadows are traced
    /// through the scene ([`crate::rtshadow`]), soft as wide as its disc and reaching as
    /// far as the view; its cascades keep only what rays don't meet (skinned, transparent).
    pub ray_traced_shadows: bool,
    pub reflection_probes: bool,
    pub bloom: bool,
    /// Objects hidden behind others aren't drawn (found against a depth pyramid, Hi-Z).
    pub occlusion_culling: bool,
    /// Screen-space subsurface scattering: surfaces light goes under have their diffuse
    /// light spread across the screen (two passes, only while one is in view, without MSAA).
    /// Off: they wrap their light round instead.
    pub subsurface: bool,
    /// Light layers: lights light only the surfaces on their layers (off: every light
    /// lights everything, whatever the layers say).
    pub light_layers: bool,
    /// Transparent surfaces (not additive ones) blended in any order, weighted by their
    /// opacity and distance (weighted blended order-independent transparency).
    pub oit: bool,
    /// Multisample anti-aliasing: samples a pixel (1: off; 2, 4 or 8) for opaque objects
    /// and the sky.
    pub msaa: u32,
    /// How many of their largest levels textures with mipmaps leave out (0: their full size;
    /// 1 half, 2 a quarter, 3 an eighth). The renderer's textures are shared by its views, so
    /// it's the renderer's: given by [`crate::Renderer::set_texture_quality`].
    pub texture_reduction: u32,
}

impl Default for Quality {
    fn default() -> Self {
        Quality {
            render_scale: 1.0,
            upscaler: Upscaler::Bilinear,
            sharpness: 0.6,
            anti_aliasing: AntiAliasing::Smaa,
            taa_history: 0.9,
            taa_clip: 1.25,
            ambient_occlusion: AmbientOcclusion::Cortao,
            ambient_occlusion_quality: 1,
            shadow_resolution: 2048,
            shadow_cascades: 3,
            shadow_distance: 60.0,
            cascade_split: 0.7,
            soft_shadows: true,
            shadow_softness: 1.0,
            ssr: true,
            ray_tracing: false,
            ray_traced_shadows: false,
            reflection_probes: true,
            bloom: true,
            msaa: 1,
            texture_reduction: 0,
            occlusion_culling: true,
            subsurface: true,
            light_layers: false,
            oit: false,
        }
    }
}

impl Quality {
    /// Whether frames are jittered and resolved over time.
    pub fn temporal(&self) -> bool {
        self.upscaler == Upscaler::DittoSr || self.anti_aliasing == AntiAliasing::Taa
    }

    /// The internal resolution for an output of `size`.
    pub fn internal_size(&self, size: [u32; 2]) -> [u32; 2] {
        let s = if self.render_scale.is_finite() {
            self.render_scale.clamp(0.25, 1.0)
        } else {
            1.0
        };
        [
            ((size[0] as f32 * s).round() as u32).max(1),
            ((size[1] as f32 * s).round() as u32).max(1),
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tonemapper {
    None,
    #[default]
    Neutral,
    Agx,
    Aces,
    /// [`Post::tonemap_lookup`]: the image in LogC looked up (Neutral without one).
    Lookup,
}

/// A colour lookup table (LUT) for the finish: its image (a strip, see
/// `umbara_assets::lut`) and how much of it shows (0 to 1).
#[derive(Clone, Debug)]
pub struct Lookup {
    pub texture: Texture,
    pub contribution: f32,
}

/// Colour grading beyond the adjustments (see the scene's `ColorGradingEffect`).
#[derive(Clone, Debug, PartialEq)]
pub struct Grading {
    /// What each channel out takes from the red, green and blue in (rows), before
    /// tonemapping.
    pub mixer: [Vec3; 3],
    /// After it, per channel: lift, gamma and gain; a hue shift (degrees).
    pub lift: Vec3,
    pub gamma: Vec3,
    pub gain: Vec3,
    pub hue_shift: f32,
    /// The curves sampled: two rows of `samples` (master, red, green, blue; hue against hue,
    /// hue against saturation, luminance against saturation, 0). None: no curves.
    pub curves: Option<std::sync::Arc<Vec<[f32; 4]>>>,
    pub samples: usize,
}

impl Default for Grading {
    fn default() -> Self {
        Grading {
            mixer: [Vec3::X, Vec3::Y, Vec3::Z],
            lift: Vec3::ZERO,
            gamma: Vec3::ONE,
            gain: Vec3::ONE,
            hue_shift: 0.0,
            curves: None,
            samples: 256,
        }
    }
}

/// How a view's image is finished.
#[derive(Clone, Debug)]
pub struct Post {
    pub tonemapper: Tonemapper,
    pub auto_exposure: bool,
    /// Stops.
    pub exposure: f32,
    pub auto_min: f32,
    pub auto_max: f32,
    pub adaptation_speed: f32,
    pub bloom_intensity: f32,
    pub bloom_threshold: f32,
    pub bloom_scatter: f32,
    pub bloom_tint: Vec3,
    pub temperature: f32,
    pub tint: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub shadows_tint: Vec3,
    pub highlights_tint: Vec3,
    /// Colour grading: none when off.
    pub grading: Option<Grading>,
    /// Tonemapping by a lookup table (with [`Tonemapper::Lookup`]).
    pub tonemap_lookup: Option<Lookup>,
    /// Colour grading's lookup table, last (the image as a screen shows it).
    pub grading_lookup: Option<Lookup>,
    pub vignette_intensity: f32,
    pub vignette_smoothness: f32,
    pub vignette_color: Vec3,
    /// A circle; otherwise the screen's shape.
    pub vignette_rounded: bool,
    /// Colour fringes towards the edges (0 to 1).
    pub chromatic_aberration: f32,
    pub ao_intensity: f32,
    pub ao_radius: f32,
    /// CORTAO's result smoothed by an edge-keeping blur.
    pub ao_denoise: bool,
    /// Worked out at half the resolution each way (a quarter of the pixels) and brought back
    /// up by depth.
    pub ao_half: bool,
    pub ssr_intensity: f32,
    pub ssr_distance: f32,
    /// Screen-space reflections: steps along each ray, how thick what's on screen is
    /// (meters), the roughest surface reflecting it (0 to 1), and how much rough surfaces
    /// blur it (0 to 1).
    pub ssr_steps: u32,
    pub ssr_thickness: f32,
    pub ssr_max_roughness: f32,
    pub ssr_blur: f32,
    /// Reflections traced through the scene, not the screen (with the quality's ray
    /// tracing on): what's off screen shows too; steps, thickness and blur unused.
    pub ssr_ray_traced: bool,
    /// Screen-space global illumination, when on.
    pub ssgi: Option<Ssgi>,
    /// Depth of field: the distance in focus (meters), and the samples for each pixel.
    pub dof_focus_distance: f32,
    pub dof_samples: u32,
    /// By hand: the depth around the focus kept sharp, how far in front and behind things
    /// take to blur to their most (meters; 0: the focus distance), and their most (pixels at
    /// 1080 lines; `dof_radius` behind, `dof_near_radius` in front). Off when both are 0.
    pub dof_focus_range: f32,
    pub dof_near_transition: f32,
    pub dof_far_transition: f32,
    pub dof_radius: f32,
    pub dof_near_radius: f32,
    /// As a lens: its focal length (millimeters; 0: the view's, from its field of view) and
    /// f-number on a 24 mm tall sensor, the most anything blurs being `dof_radius`.
    pub dof_physical: bool,
    pub dof_focal_length: f32,
    pub dof_aperture: f32,
    /// Motion blur: the share of a frame's motion smeared (0: off, 1: all of it).
    pub motion_blur: f32,
    /// Contrast adaptive sharpening of the final image (0: off, 1: the most).
    pub sharpening: f32,
    /// Local exposure: how far each area goes towards a mid grey (0: off, 1: halfway in
    /// stops), and the most it changes (stops).
    pub local_exposure: f32,
    pub local_exposure_limit: f32,
    /// Volumetric fog (0 density: none): per meter at `fog_height`, thinning by
    /// `fog_falloff` per meter above it; how it scatters light (-1 back to 1 forward), its
    /// tint, how much the sky lights it, how far it's drawn, its quality (16 Low, 32 Medium,
    /// 64 High) and how much point and spot lights light it.
    pub fog_density: f32,
    pub fog_height: f32,
    pub fog_falloff: f32,
    pub fog_anisotropy: f32,
    pub fog_tint: Vec3,
    pub fog_ambient: f32,
    pub fog_distance: f32,
    pub fog_steps: u32,
    pub fog_local_lights: f32,
    /// God rays (0 intensity: none): the sun's light streaming across the screen around
    /// what's in front of it. How bright, the sky's brightness that lights them, the share of
    /// the way to the sun they reach, how fast they fade along it, in how many samples, and
    /// their colour.
    pub godrays_intensity: f32,
    pub godrays_threshold: f32,
    pub godrays_length: f32,
    pub godrays_decay: f32,
    pub godrays_samples: u32,
    pub godrays_tint: Vec3,
}

/// Screen-space global illumination: light bouncing off what's on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ssgi {
    /// Its strength, the diffuse reflectance folded in.
    pub intensity: f32,
    /// Traced at 1 / this of the size each way (1 to 4).
    pub divisor: u32,
    /// Rays a pixel (1 to 8), depth checks a ray (4 to 32).
    pub rays: u32,
    pub steps: u32,
    /// How far rays go, and the depth a hit may be behind what's seen (meters).
    pub radius: f32,
    pub thickness: f32,
    /// The brightest a sample may be (luminance).
    pub radiance_clamp: f32,
    /// Receivers farther than this (meters) get none (fading over its last fifth).
    pub max_distance: f32,
    /// Each hit narrowed down by two more checks.
    pub refine: bool,
    /// How strictly unlikely hits are rejected (0 to 1).
    pub hit_rejection: f32,
    /// The smoothing's tap spacing (1 to 2).
    pub spatial_radius: f32,
    /// Accumulated over frames with this weight of history, when on.
    pub temporal: Option<f32>,
    /// The scene's ambient light taken out first: how much of it, and the reflectance it's
    /// estimated with.
    pub ambient: Option<(f32, f32)>,
    /// How much shadows stay over it (0 to 1): its light limited, by this much, to what the
    /// pixel already had (a shadow tinted rather than lit up).
    pub keep_shadows: f32,
    /// The GI alone in place of the image.
    pub debug: bool,
}

impl Default for Ssgi {
    fn default() -> Self {
        Ssgi {
            intensity: 0.3,
            divisor: 2,
            rays: 4,
            steps: 8,
            radius: 3.0,
            thickness: 0.25,
            radiance_clamp: 4.0,
            max_distance: 60.0,
            refine: true,
            hit_rejection: 0.75,
            spatial_radius: 1.0,
            temporal: None,
            ambient: None,
            keep_shadows: 0.75,
            debug: false,
        }
    }
}

impl Default for Post {
    fn default() -> Self {
        Post {
            tonemapper: Tonemapper::Neutral,
            auto_exposure: false,
            exposure: 0.0,
            auto_min: -4.0,
            auto_max: 4.0,
            adaptation_speed: 2.0,
            bloom_intensity: 0.4,
            bloom_threshold: 1.0,
            bloom_scatter: 0.7,
            bloom_tint: Vec3::ONE,
            temperature: 0.0,
            tint: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            shadows_tint: Vec3::ONE,
            highlights_tint: Vec3::ONE,
            grading: None,
            tonemap_lookup: None,
            grading_lookup: None,
            vignette_intensity: 0.0,
            vignette_smoothness: 0.4,
            vignette_color: Vec3::ZERO,
            vignette_rounded: false,
            chromatic_aberration: 0.0,
            ao_intensity: 1.0,
            ao_radius: 0.6,
            ao_denoise: true,
            ao_half: false,
            ssr_intensity: 1.0,
            ssr_distance: 40.0,
            ssr_steps: 32,
            ssr_thickness: 0.3,
            ssr_max_roughness: 0.6,
            ssr_blur: 0.0,
            ssr_ray_traced: false,
            ssgi: None,
            dof_focus_distance: 10.0,
            dof_samples: 24,
            dof_focus_range: 3.0,
            dof_near_transition: 0.0,
            dof_far_transition: 0.0,
            dof_radius: 0.0,
            dof_near_radius: 0.0,
            dof_physical: false,
            dof_focal_length: 50.0,
            dof_aperture: 2.8,
            motion_blur: 0.0,
            sharpening: 0.0,
            local_exposure: 0.0,
            local_exposure_limit: 2.0,
            fog_density: 0.0,
            fog_height: 0.0,
            fog_falloff: 0.15,
            fog_anisotropy: 0.6,
            fog_tint: Vec3::ONE,
            fog_ambient: 0.5,
            fog_distance: 80.0,
            fog_steps: 32,
            fog_local_lights: 1.0,
            godrays_intensity: 0.0,
            godrays_threshold: 1.0,
            godrays_length: 0.8,
            godrays_decay: 0.97,
            godrays_samples: 64,
            godrays_tint: Vec3::ONE,
        }
    }
}

/// A baked reflection probe in the view.
#[derive(Clone, Debug)]
pub struct Probe {
    /// The baked cubemap: six faces of `size`² RGBA16F texels, each face's mips after it
    /// (see [`crate::probes::ProbeImage`]). None for a realtime probe.
    pub image: Option<Arc<crate::probes::ProbeImage>>,
    /// A realtime probe: captured by the renderer from what it draws, again whenever this
    /// number changes.
    pub realtime: Option<u64>,
    /// Meters, inside its box from each wall, over which it fades in.
    pub blend: f32,
    pub key: String,
    pub center: Vec3,
    pub half_size: Vec3,
    pub box_projection: bool,
    pub importance: f32,
    pub intensity: f32,
    /// The layers a realtime probe captures (bit n: layer n).
    pub culling_mask: u32,
}

/// A post-processing shader's material over a view's image, at a weight (0: no effect, 1:
/// the effect's own image).
#[derive(Clone, Debug)]
pub struct PostEffect {
    pub material: Arc<Material>,
    pub weight: f32,
}

/// What a view shows instead of the lit colour: one part of what makes it (the Scene view's
/// shading menu).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebugView {
    #[default]
    Lit = 0,
    /// The surfaces' colour, unlit.
    Albedo = 1,
    /// Their normals (after normal maps), as colours: x red, y green, z blue.
    Normals = 2,
    /// The light alone, on grey surfaces.
    LightingOnly = 3,
    /// Ambient occlusion: the material's and the screen's, together.
    AmbientOcclusion = 4,
    Roughness = 5,
    Metallic = 6,
    /// Every triangle's edges, hidden ones too, over black.
    Wireframe = 7,
    /// How many surfaces each pixel draws, one over another: brighter, more of them (the
    /// GPU's work wasted on what's hidden).
    Overdraw = 8,
    /// The scene path traced (light bouncing all round it, through every light's shadow),
    /// more paths averaged each frame while nothing changes: a reference to compare with.
    PathTraced = 9,
}

impl DebugView {
    pub const ALL: [DebugView; 10] = [
        DebugView::Lit,
        DebugView::Albedo,
        DebugView::Normals,
        DebugView::LightingOnly,
        DebugView::AmbientOcclusion,
        DebugView::Roughness,
        DebugView::Metallic,
        DebugView::Wireframe,
        DebugView::Overdraw,
        DebugView::PathTraced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DebugView::Lit => "Lit",
            DebugView::Albedo => "Albedo",
            DebugView::Normals => "Normals",
            DebugView::LightingOnly => "Lighting Only",
            DebugView::AmbientOcclusion => "Ambient Occlusion",
            DebugView::Roughness => "Roughness",
            DebugView::Metallic => "Metallic",
            DebugView::Wireframe => "Wireframe",
            DebugView::Overdraw => "Overdraw",
            DebugView::PathTraced => "Path Traced",
        }
    }
}

/// The wind blowing through a view's scene: what its wind zones add up to. Each object's
/// vertex function reads it where the object stands (`in.wind`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wind {
    /// The wind blowing everywhere: its direction × strength (world space).
    pub direction: Vec3,
    /// How gusty it is everywhere.
    pub turbulence: f32,
    /// Winds blowing out from a point, fading to nothing at their radius.
    pub spheres: Vec<WindSphere>,
}

/// A wind blowing out from a point (see [`Wind::spheres`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindSphere {
    pub position: Vec3,
    pub radius: f32,
    pub strength: f32,
    pub turbulence: f32,
}

impl Wind {
    /// The wind at `p`: xyz its direction × strength, w how gusty it is.
    pub fn at(&self, p: Vec3) -> Vec4 {
        let mut w = self.direction.extend(self.turbulence);
        for s in &self.spheres {
            let d = p - s.position;
            let dist = d.length();
            if s.radius <= 0.0 || dist >= s.radius {
                continue;
            }
            let fade = 1.0 - dist / s.radius;
            // At its very centre, up.
            let dir = if dist > 1e-4 { d / dist } else { Vec3::Y };
            w += (dir * s.strength * fade).extend(s.turbulence * fade);
        }
        w
    }
}

/// One camera's view of the scene.
#[derive(Clone, Debug)]
pub struct View {
    pub view: Mat4,
    /// Without jitter (the renderer adds it when resolving over time).
    pub proj: Mat4,
    pub eye: Vec3,
    pub forward: Vec3,
    pub orthographic: bool,
    pub near: f32,
    pub far: f32,
    pub clear: Clear,
    pub environment: Environment,
    pub lights: Vec<Light>,
    /// The pictures its lights shine through (their [`LightCookie::index`]).
    pub cookies: Vec<Texture>,
    /// The wind blowing through it.
    pub wind: Wind,
    pub probes: Vec<Probe>,
    pub quality: Quality,
    pub post: Post,
    /// The editor's ground grid: its line brightness (linear).
    pub grid: Option<f32>,
    /// What's shown instead of the lit colour (the Scene view's debug views).
    pub debug: DebugView,
    /// Seconds since the last frame (for automatic exposure).
    pub dt: f32,
    /// Seconds of game time, for shaders that move with it.
    pub time: f32,
    /// The project's post-processing shaders, in order: after depth of field and motion blur,
    /// before bloom, exposure and tonemapping.
    pub effects: Vec<PostEffect>,
    /// Particle systems, simulated and drawn on the GPU (each view keeps its own particles).
    pub particles: Vec<ParticleDraw>,
    /// Decals, projected over the opaque objects.
    pub decals: Vec<DecalDraw>,
    /// What's on the negative side of this plane (xyz its normal, w its distance: kept
    /// where `dot(n, p) + w >= 0`) isn't drawn: a mirror's view leaves out what's behind the
    /// mirror. Zero: nothing left out.
    pub clip_plane: glam::Vec4,
    /// A flat mirror in view: drawn first, through its own view, then reflected by it.
    pub planar: Option<Box<PlanarView>>,
    /// Only its lit HDR image is read (a mirror's view, a probe's face): drawn up to there,
    /// with no temporal resolve, lens, effects or post-processing after it.
    pub hdr_only: bool,
    /// The camera cut to elsewhere since its last frame (another camera, a jump): nothing of
    /// that frame carried over, no motion from it (a frame blurred whole), no history.
    pub cut: bool,
    /// Realtime light probes to trace once more this frame (see [`crate::gi`]).
    pub gi: Vec<crate::gi::GiProbes>,
    /// The scene's baked lightmap, which items with a place in it read.
    pub lightmap: Option<Texture>,
    /// Realtime global illumination (see [`crate::RealtimeGi`]): what isn't lightmapped
    /// takes its ambient light from its probes.
    pub realtime_gi: Option<crate::RealtimeGi>,
}

/// A planar reflection: the view of what a mirror shows, and which object is the mirror.
#[derive(Clone, Debug)]
pub struct PlanarView {
    pub view: View,
    /// The mirror's draw item id (it isn't drawn in its own reflection).
    pub mirror: u32,
    pub intensity: f32,
    /// The share of the camera's resolution it's drawn at.
    pub scale: f32,
    /// How much softer what it reflects gets the higher above it that is: meters of spread
    /// for each meter (0: sharp throughout).
    pub blur: f32,
}

impl View {
    /// What a flat mirror through `point`, facing `normal`, shows from this view: the view
    /// reflected across it (drawn flipped left to right, so triangles keep facing the same
    /// way: sampled flipped back), with what's behind the mirror left out (`clip_offset`
    /// meters of it kept). Cheaper than this view: no anti-aliasing, reflections, ambient
    /// occlusion, bloom or post-processing.
    pub fn mirrored(&self, point: Vec3, normal: Vec3, clip_offset: f32) -> View {
        let mut n = normal.normalize_or(Vec3::Y);
        if n.dot(self.eye - point) < 0.0 {
            n = -n;
        }
        let r = |v: Vec3| v - 2.0 * v.dot(n) * n;
        let reflect = Mat4::from_cols(
            r(Vec3::X).extend(0.0),
            r(Vec3::Y).extend(0.0),
            r(Vec3::Z).extend(0.0),
            (2.0 * n.dot(point) * n).extend(1.0),
        );
        let flip = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        let mut v = View::new(
            self.view * reflect,
            flip * self.proj,
            self.orthographic,
            self.near,
            self.far,
        );
        v.clear = self.clear;
        v.hdr_only = true;
        v.environment = self.environment.clone();
        v.lights = self.lights.clone();
        v.probes = self.probes.clone();
        v.decals = self.decals.clone();
        v.lightmap = self.lightmap.clone();
        // Lit by the same probes, which the camera's view traces.
        v.realtime_gi = self
            .realtime_gi
            .map(|g| crate::RealtimeGi { update: false, ..g });
        v.dt = self.dt;
        v.cut = self.cut;
        v.time = self.time;
        let mut q = self.quality;
        q.render_scale = 1.0;
        q.upscaler = Upscaler::Bilinear;
        q.anti_aliasing = AntiAliasing::None;
        q.ambient_occlusion = AmbientOcclusion::Off;
        q.ssr = false;
        q.bloom = false;
        q.msaa = 1;
        q.occlusion_culling = false;
        v.quality = q;
        v.post.auto_exposure = false;
        v.clip_plane = n.extend(-n.dot(point) + clip_offset.max(0.0));
        v
    }

    /// A view through `view` and `proj`, with default lighting and quality.
    pub fn new(view: Mat4, proj: Mat4, orthographic: bool, near: f32, far: f32) -> View {
        let inv = view.inverse();
        View {
            view,
            proj,
            eye: inv.transform_point3(Vec3::ZERO),
            forward: inv.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z),
            orthographic,
            near,
            far,
            clear: Clear::Sky,
            environment: Environment::default(),
            lights: Vec::new(),
            cookies: Vec::new(),
            wind: Wind::default(),
            probes: Vec::new(),
            quality: Quality::default(),
            post: Post::default(),
            grid: None,
            debug: DebugView::Lit,
            dt: 1.0 / 60.0,
            time: 0.0,
            effects: Vec::new(),
            particles: Vec::new(),
            decals: Vec::new(),
            clip_plane: glam::Vec4::ZERO,
            planar: None,
            hdr_only: false,
            cut: false,
            gi: Vec::new(),
            lightmap: None,
            realtime_gi: None,
        }
    }

    pub fn view_proj(&self) -> Mat4 {
        self.proj * self.view
    }
}

/// How a sampler reads a texture.
pub(crate) fn sampler_key(i: &TextureImport) -> (TextureFilter, TextureWrap, u8, bool) {
    (i.filter, i.wrap, i.anisotropy.clamp(1, 16), i.mipmaps)
}

/// How a particle system's particles are drawn.
#[derive(Clone, Debug)]
pub enum ParticleLook {
    /// Squares facing the eye.
    Billboard,
    /// Stretched along their way, by this much per meter a second.
    Stretched(f32),
    /// A mesh each (its cache key and data), lit a little by the sun.
    Mesh(String, std::sync::Arc<umbara_assets::MeshData>),
}

/// Particles going through surfaces the camera sees bounce off them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParticleCollision {
    /// Of the speed into the surface, how much comes back (0 none, 1 all).
    pub bounce: f32,
    /// Of the speed along it, how much is kept.
    pub keep: f32,
    /// Of its lifetime, how much a particle loses each time.
    pub lifetime_loss: f32,
    /// Dies as it touches.
    pub kill: bool,
}

/// A texture of frames in a grid, shown in turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParticleSheet {
    pub columns: u32,
    pub rows: u32,
    /// Frames a second; `None`: all of them over a particle's life.
    pub fps: Option<f32>,
    /// Each particle starts at a frame of its own.
    pub random_start: bool,
}

/// Another system that gets particles where this one's die or touch something.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParticleSubEmitter {
    pub target: u64,
    pub count: u32,
    pub on_collision: bool,
}

/// A particle system as the GPU simulates and draws it. Its emitter (rate, bursts, a
/// script's emits) runs on the CPU, which counts the particles born; the renderer gives
/// each view the ones it hasn't yet, and moves them on by how much `time` went on.
/// Particles a script emitted with parameters: where they start and how they go (the
/// world's), their colour (linear, multiplying the system's), size and life.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ParticleEmission {
    /// When it was made: the system's seconds of running (as `ParticleDraw::time`).
    pub time: f64,
    pub first: u64,
    pub count: u32,
    pub position: Option<Vec3>,
    pub velocity: Option<Vec3>,
    pub color: Option<[f32; 4]>,
    pub size: Option<f32>,
    pub lifetime: Option<f32>,
}

#[derive(Clone, Debug)]
pub struct ParticleDraw {
    /// Particles scripts emitted with parameters: their numbers (the first, how many) and
    /// what they set (the newest 16).
    pub emissions: Vec<ParticleEmission>,
    pub id: u64,
    pub world: Mat4,
    /// The most alive at once (new ones replace the oldest).
    pub max: u32,
    /// Particles its emitter made since it started.
    pub born: u64,
    /// Seconds it has run.
    pub time: f64,
    /// Bumped to forget those alive.
    pub generation: u32,
    pub seed: u32,
    /// Born into the world (else they move with the system).
    pub world_space: bool,
    /// 0 point, 1 sphere, 2 hemisphere, 3 cone, 4 box.
    pub shape: u32,
    pub radius: f32,
    /// The cone's, radians.
    pub angle: f32,
    pub box_size: Vec3,
    pub lifetime: [f32; 2],
    pub speed: [f32; 2],
    pub size: [f32; 2],
    /// Radians a second.
    pub spin: [f32; 2],
    /// In the particles' space.
    pub gravity: Vec3,
    pub drag: f32,
    /// Colour (linear, times intensity) and opacity, and size (a share of the first), over
    /// a particle's life.
    pub colors: [[f32; 4]; 16],
    pub sizes: [f32; 16],
    /// Strength, frequency, scroll speed.
    pub noise: Option<[f32; 3]>,
    pub collision: Option<ParticleCollision>,
    pub sheet: Option<ParticleSheet>,
    /// Points, seconds, width (a share of the size).
    pub trail: Option<(u32, f32, f32)>,
    pub sub_emitter: Option<ParticleSubEmitter>,
    pub look: ParticleLook,
    pub additive: bool,
    /// Its picture (a soft dot when none).
    pub texture: Option<Texture>,
}

/// A decal: a box (`world` turns, places and sizes a unit cube) whose picture lands on what's
/// inside it, facing back along its forward (-Z).
#[derive(Clone, Debug)]
pub struct DecalDraw {
    pub world: Mat4,
    /// Linear colour and opacity (the picture's multiplied by it).
    pub color: [f32; 4],
    pub texture: Option<Texture>,
}

/// What a kind of pass asked the GPU for while a frame was recorded: its draws, the
/// instances and triangles they drew, and how often the state changed between them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassStats {
    /// Draws: each of a multi-draw's counted.
    pub draws: u32,
    /// The calls the CPU made to draw (a multi-draw is one).
    pub calls: u32,
    pub instances: u32,
    pub triangles: u64,
    /// Pipelines set.
    pub pipelines: u32,
    /// Materials' (and objects') bind groups set.
    pub bind_groups: u32,
    /// Vertex and index buffers set.
    pub buffers: u32,
}

impl PassStats {
    /// One draw of `instances` copies of a mesh of `indices` indices, by one call.
    /// A draw sent with others in one call (counted apart: [`PassStats::calls`]).
    pub(crate) fn gathered(&mut self, indices: u32, instances: u32) {
        self.draws += 1;
        self.instances += instances;
        self.triangles += u64::from(indices / 3) * u64::from(instances);
    }

    pub(crate) fn draw(&mut self, indices: u32, instances: u32) {
        self.draws += 1;
        self.calls += 1;
        self.instances += instances;
        self.triangles += u64::from(indices / 3) * u64::from(instances);
    }

    pub fn add(&mut self, o: &PassStats) {
        self.draws += o.draws;
        self.calls += o.calls;
        self.instances += o.instances;
        self.triangles += o.triangles;
        self.pipelines += o.pipelines;
        self.bind_groups += o.bind_groups;
        self.buffers += o.buffers;
    }
}

/// What a frame asked the GPU to draw, counted as it was recorded (every view of it: the
/// cameras, mirrors and realtime reflection probes' faces).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawStats {
    /// The passes that draw what a view sees: prepass, opaque and transparent (or a debug
    /// view instead of the lit ones).
    pub main: PassStats,
    /// Shadow maps: the cascades and the atlas's tiles drawn again.
    pub shadows: PassStats,
    /// Views drawn.
    pub views: u32,
    /// The pipeline-and-material pairs the opaque passes drew, added up over the views.
    pub material_groups: u32,
    /// Opaque objects in view that occlusion culling left out.
    pub occluded: u32,
    /// Objects' records written to the GPU (those new or changed; the rest kept from before).
    pub objects_written: u32,
    /// Meshlets of the objects culling on the GPU tested (each instance's), and those it left
    /// out (out of view, facing away or hidden), as last counted.
    pub meshlets: u32,
    pub meshlets_culled: u32,
    /// The same for the shadow cascades' big casters.
    pub shadow_meshlets: u32,
    pub shadow_meshlets_culled: u32,
}

impl DrawStats {
    pub fn add(&mut self, o: &DrawStats) {
        self.main.add(&o.main);
        self.shadows.add(&o.shadows);
        self.views += o.views;
        self.material_groups += o.material_groups;
        self.occluded += o.occluded;
        self.objects_written += o.objects_written;
        self.meshlets += o.meshlets;
        self.meshlets_culled += o.meshlets_culled;
        self.shadow_meshlets += o.shadow_meshlets;
        self.shadow_meshlets_culled += o.shadow_meshlets_culled;
    }
}

#[cfg(test)]
mod sky_tests {
    use super::*;
    use std::sync::Arc;

    /// An HDRI imported again (another picture, the same key) makes the sky's lighting again.
    #[test]
    fn a_reimported_hdri_is_another_sky() {
        let hdri = || Texture {
            key: "sky.hdr".into(),
            image: Arc::new(umbara_assets::ImageData::default()),
            import: Default::default(),
        };
        let mut env = Environment {
            hdri: Some(hdri()),
            ..Default::default()
        };
        let before = env.sky_key();
        assert_eq!(env.sky_key(), before, "the same while it is");
        let kept = env.hdri.clone();
        env.hdri = Some(hdri());
        assert_ne!(env.sky_key(), before);
        drop(kept);
    }

    /// The sky is captured again for what changes it: not its ambient light (applied over
    /// it), not a sun it doesn't show, and not each small step of a sun that moves.
    #[test]
    fn skies_are_captured_again_only_for_what_they_show() {
        let mut env = Environment {
            sky: SkyMode::Physical,
            sun: (Vec3::new(0.3, -0.8, 0.2), Vec3::ONE),
            ..Default::default()
        };
        let before = env.sky_key();
        env.ambient_intensity += 0.5;
        env.ambient_color = Vec3::new(0.2, 0.3, 0.4);
        assert_eq!(env.sky_key(), before, "ambient light");
        env.sun.0 += Vec3::splat(0.0004);
        assert_eq!(env.sky_key(), before, "a frame's step");
        env.sun.0 = Vec3::new(0.3, -0.5, 0.6);
        assert_ne!(env.sky_key(), before, "a sun elsewhere");
        env.sky = SkyMode::Gradient;
        let gradient = env.sky_key();
        env.sun.0 = Vec3::new(-0.9, -0.1, 0.0);
        assert_eq!(env.sky_key(), gradient, "a sun it doesn't show");
    }
}

#[cfg(test)]
mod material_tests {
    use super::*;

    /// Standard materials scatter with their Subsurface on; Unlit ones never.
    #[test]
    fn only_subsurface_materials_scatter() {
        let mut m = Material::default();
        assert!(!m.scatters());
        m.subsurface = Some(Subsurface {
            color: [1.0, 0.3, 0.2],
            spread: 0.5,
            thickness: 1.0,
        });
        assert!(m.scatters());
        m.shading = Shading::Unlit;
        assert!(!m.scatters());
    }
}
