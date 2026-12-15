//! Settings that aren't components: a scene's lighting (its sky, ambient light, reflections
//! and fog, in *Window → Lighting*), and a project's graphics quality (*Project Settings →
//! Graphics*), which built games carry and scripts can change.

use bevy_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::components::{Color, PhysicsMaterialRef, PostProfileRef, TextureRef};

/// What fills the background and lights the scene from all around.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum SkyMode {
    /// A sky computed from the sun (the first directional light): blue above, a bright
    /// horizon, the sun's disc; it follows the time of day.
    #[default]
    Procedural,
    /// The air as light crosses it, worked out from the sun (the first directional light):
    /// blue by day, red at sunset and dark at night, the sun's own light reddened as it sets;
    /// with clouds if asked for.
    Physical,
    /// Three colours: above, at the horizon and below.
    Gradient,
    /// A panoramic HDR image (equirectangular).
    Hdri,
    /// One colour.
    Color,
}

/// Where the ambient light comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum AmbientMode {
    /// The sky, all around (image-based lighting).
    #[default]
    Sky,
    /// The gradient's three colours.
    Gradient,
    /// One colour.
    Color,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum FogMode {
    /// From nothing at `fog_start` to full at `fog_end`.
    Linear,
    #[default]
    Exponential,
    /// Clear nearby, thickening quickly further away.
    ExponentialSquared,
}

/// A scene's sky, ambient light, reflections and fog.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Lighting {
    pub sky: SkyMode,
    /// Procedural: the sky's colour.
    pub sky_tint: Color,
    /// Physical and Procedural: the ground's colour, how much air the light crosses (1 is
    /// Earth's) and the sun disc's size.
    pub ground_color: Color,
    pub atmosphere: f32,
    pub sun_size: f32,
    /// Physical: the haze in the air (dust, water; 1 a clear day): a paler sky, a glow round
    /// the sun, a redder sunset.
    pub haze: f32,
    /// Physical: a layer of clouds, how much of the sky they cover (0 to 1) and how thick
    /// they are (1: cumulus), its base's height and its thickness (meters).
    pub clouds: bool,
    pub cloud_coverage: f32,
    pub cloud_density: f32,
    pub cloud_height: f32,
    pub cloud_thickness: f32,
    /// The wind that carries them: its speed (meters a second) and where it blows to (degrees
    /// round from +Z towards +X).
    pub cloud_wind_speed: f32,
    pub cloud_wind_direction: f32,
    /// How dark their shadows on the ground (0: none); cast through the sun's light (where it
    /// has no cookie of its own).
    pub cloud_shadows: f32,
    /// Gradient.
    pub gradient_top: Color,
    pub gradient_horizon: Color,
    pub gradient_bottom: Color,
    /// HDRI: the image, its turn around the vertical (degrees) and its exposure (stops).
    pub hdri: TextureRef,
    pub hdri_rotation: f32,
    pub hdri_exposure: f32,
    /// Color.
    pub sky_color: Color,
    pub ambient: AmbientMode,
    pub ambient_intensity: f32,
    pub ambient_color: Color,
    /// How strongly the sky shows in shiny surfaces.
    pub reflection_intensity: f32,
    pub fog: bool,
    pub fog_mode: FogMode,
    pub fog_color: Color,
    pub fog_density: f32,
    pub fog_start: f32,
    pub fog_end: f32,
}

impl Default for Lighting {
    fn default() -> Self {
        Lighting {
            sky: SkyMode::Procedural,
            sky_tint: Color::rgb(0.5, 0.5, 0.5),
            ground_color: Color::rgb(0.37, 0.35, 0.34),
            atmosphere: 1.0,
            sun_size: 0.04,
            haze: 1.0,
            clouds: false,
            cloud_coverage: 0.4,
            cloud_density: 1.0,
            cloud_height: 1500.0,
            cloud_thickness: 1500.0,
            cloud_wind_speed: 10.0,
            cloud_wind_direction: 70.0,
            cloud_shadows: 0.8,
            gradient_top: Color::rgb(0.35, 0.5, 0.75),
            gradient_horizon: Color::rgb(0.75, 0.78, 0.82),
            gradient_bottom: Color::rgb(0.3, 0.29, 0.28),
            hdri: TextureRef::default(),
            hdri_rotation: 0.0,
            hdri_exposure: 0.0,
            sky_color: Color::rgb(0.19, 0.30, 0.47),
            ambient: AmbientMode::Sky,
            ambient_intensity: 1.0,
            ambient_color: Color::rgb(0.21, 0.23, 0.26),
            reflection_intensity: 1.0,
            fog: false,
            fog_mode: FogMode::Exponential,
            fog_color: Color::rgb(0.5, 0.5, 0.5),
            fog_density: 0.01,
            fog_start: 10.0,
            fog_end: 300.0,
        }
    }
}

/// Everything a scene keeps besides its entities.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneSettings {
    pub lighting: Lighting,
    pub occlusion: OcclusionSettings,
    pub navigation: NavigationSettings,
    pub lightmaps: LightmapSettings,
    pub realtime_gi: RealtimeGiSettings,
    pub light_probes: LightProbeSettings,
}

/// How a scene's light probe groups are baked (Lighting > Bake Light Probes).
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct LightProbeSettings {
    /// Times light bounces before it reaches a probe: 1, only off what lights light; each
    /// more bakes the groups again, what's inside them lit by the bake before (brighter in a
    /// room of pale walls, a bake longer).
    pub bounces: u32,
}

impl Default for LightProbeSettings {
    fn default() -> Self {
        LightProbeSettings { bounces: 3 }
    }
}

/// Global illumination in real time (Lighting > Realtime Global Illumination): a grid of
/// probes over the scene traced against it every frame, lighting every pixel of what isn't
/// lightmapped with the light that bounced round it.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct RealtimeGiSettings {
    pub enabled: bool,
    /// Probes over the scene, or rays from every pixel.
    pub mode: RealtimeGiMode,
    /// Meters between probes (wider in big scenes: 32 768 probes at most).
    pub spacing: f32,
    pub intensity: f32,
    /// How much of each frame's light the next keeps (0 to 0.99): higher, smoother and
    /// slower to follow a change.
    pub smoothing: f32,
}

impl Default for RealtimeGiSettings {
    fn default() -> Self {
        RealtimeGiSettings {
            enabled: false,
            mode: RealtimeGiMode::Probes,
            spacing: 2.0,
            intensity: 1.0,
            smoothing: 0.95,
        }
    }
}

/// How realtime global illumination finds its light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum RealtimeGiMode {
    /// A grid of probes over the scene, Spacing apart: cheap, and soft (light changes no
    /// quicker than the probes are apart).
    #[default]
    Probes,
    /// Rays from every pixel (at half the view's resolution), their samples reused over
    /// frames and between neighbours (ReSTIR GI), the bounces after the first from a cache of
    /// the scene's light: as sharp as the scene's own corners and contact, dearer. Spacing
    /// and Smoothing don't count.
    PerPixel,
}

/// How a scene's lightmaps are baked (Lighting > Bake Lightmaps), and the bake.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct LightmapSettings {
    /// Texels a meter: more, sharper (longer bakes, more memory).
    pub texels_per_meter: f32,
    /// The lightmap's side at most, in texels: lower densities are used when the objects
    /// don't fit.
    pub max_size: u32,
    /// Paths a texel: more, less noise.
    pub samples: u32,
    /// Times light bounces after the first surface it meets.
    pub bounces: u32,
    /// The bake (none: what's marked Static Lightmap is lit by the sky, as the rest).
    pub data: crate::components::LightmapRef,
}

impl Default for LightmapSettings {
    fn default() -> Self {
        LightmapSettings {
            texels_per_meter: 8.0,
            max_size: 2048,
            samples: 256,
            bounces: 3,
            data: crate::components::LightmapRef::default(),
        }
    }
}

/// How a scene's occlusion culling is baked, and the bake (Window > Occlusion Culling).
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct OcclusionSettings {
    /// Each cell's side, in meters: smaller, closer to what's really seen (more cells, a
    /// longer bake, a bigger file).
    pub cell_size: f32,
    /// What each cell's corners see in each direction, in pixels: occluders thinner than a
    /// pixel there don't hide anything.
    pub resolution: u32,
    /// The bake (none: nothing is culled).
    pub data: crate::components::OcclusionRef,
}

impl Default for OcclusionSettings {
    fn default() -> Self {
        OcclusionSettings {
            cell_size: 8.0,
            resolution: 128,
            data: Default::default(),
        }
    }
}

/// How a scene's navmesh is baked, and the bake (Window > Navigation): from the colliders
/// that don't move (on these layers), for agents of this size.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct NavigationSettings {
    /// How far agents keep from walls (meters).
    pub agent_radius: f32,
    /// The room agents need above the ground.
    pub agent_height: f32,
    /// The highest step agents climb.
    pub max_climb: f32,
    /// The steepest ground they walk (degrees).
    pub max_slope: f32,
    /// The ground is sampled in cells this wide: smaller follows walls more closely (a
    /// longer bake); about half the agent's radius is a good start.
    pub cell_size: f32,
    /// And this tall.
    pub cell_height: f32,
    /// Cells along a tile's side: an obstacle that moves bakes its tiles again.
    pub tile_size: u32,
    /// Islands smaller than this (square meters) are left out.
    pub min_region_area: f32,
    /// The collider layers walked on (and in the way): a bit for each.
    pub layers: u32,
    /// The bake (none: agents have nowhere to walk).
    pub data: crate::components::NavMeshRef,
}

impl Default for NavigationSettings {
    fn default() -> Self {
        NavigationSettings {
            agent_radius: 0.4,
            agent_height: 1.8,
            max_climb: 0.4,
            max_slope: 45.0,
            cell_size: 0.2,
            cell_height: 0.1,
            tile_size: 64,
            min_region_area: 0.6,
            layers: u32::MAX,
            data: Default::default(),
        }
    }
}

/// How a frame smaller than the screen is brought up to its size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum Upscaler {
    /// Each pixel made a square block, unblurred: a pixelated look (pixel art games, with a
    /// low render scale). First: the options go from the plainest to the sharpest.
    Point,
    /// Stretched smoothly: cheap, softer as the scale goes down.
    #[default]
    Bilinear,
    /// DittoSR 0.7.1: temporal reconstruction from several frames, sharp even well below
    /// full resolution. It also smooths edges (no other anti-aliasing is needed).
    DittoSr,
}

/// Frame generation: how many frames are shown for each one drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum FrameGeneration {
    #[default]
    Off,
    /// One image made between each two frames: twice the frames shown.
    X2,
    /// Two: three times the frames.
    X3,
    /// Three: four times the frames.
    X4,
    /// As many as bring the game up to the screen's refresh rate (none when it's there).
    Auto,
}

impl FrameGeneration {
    /// The frames shown for each one drawn, a fixed choice (1 when off; none for Auto).
    pub fn multiplier(self) -> Option<u32> {
        match self {
            FrameGeneration::Off => Some(1),
            FrameGeneration::X2 => Some(2),
            FrameGeneration::X3 => Some(3),
            FrameGeneration::X4 => Some(4),
            FrameGeneration::Auto => None,
        }
    }

    pub fn is_on(self) -> bool {
        self != FrameGeneration::Off
    }
}

/// HDR output: the game shown brighter than white on displays that can (the player only; the
/// editor stays SDR).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum HdrOutput {
    /// SDR everywhere.
    #[default]
    Off,
    /// HDR wherever the window can show it.
    On,
    /// HDR only when the display is in HDR (Windows' "Use HDR", an HDR monitor on a Mac).
    Auto,
}

impl HdrOutput {
    /// Whether HDR is asked for, and if so whether only on a display that says it's in HDR
    /// (Auto).
    pub fn asked(self) -> Option<bool> {
        match self {
            HdrOutput::Off => None,
            HdrOutput::On => Some(false),
            HdrOutput::Auto => Some(true),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum AntiAliasing {
    None,
    /// Fast, a little soft.
    Fxaa,
    /// Sharper edges than FXAA for a little more.
    #[default]
    Smaa,
    /// Temporal: the smoothest, also on thin details and shimmering; can blur fast motion a
    /// little.
    Taa,
}

/// Multisample anti-aliasing: samples a pixel for opaque objects' edges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum Msaa {
    #[default]
    Off,
    X2,
    X4,
    X8,
}

impl Msaa {
    /// Samples a pixel (1 when off).
    pub fn samples(self) -> u32 {
        match self {
            Msaa::Off => 1,
            Msaa::X2 => 2,
            Msaa::X4 => 4,
            Msaa::X8 => 8,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum AmbientOcclusion {
    Off,
    /// Ground-truth AO (horizon based): the usual choice.
    Gtao,
    /// Circular-occluder ray-traced AO: closer to ray-traced references, steadier between
    /// quality levels.
    #[default]
    Cortao,
}

/// How reflections find what they reflect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ReflectionTracing {
    /// Marching through the screen's depth: only what's on screen.
    #[default]
    ScreenSpace,
    /// Traced through the scene (with ray tracing on in the graphics settings): what's
    /// behind the camera or hidden too.
    RayTraced,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum QualityLevel {
    Low,
    #[default]
    Medium,
    High,
}

/// How sharp shadow maps are: their size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ShadowQuality {
    Off,
    /// 1024 px.
    Low,
    /// 2048 px.
    #[default]
    Medium,
    /// 4096 px.
    High,
}

/// How sharp textures are: the size textures with mipmaps go to the GPU at (their largest
/// levels left out). Less memory and faster loading for less detail up close; pictures
/// without mipmaps (the interface's), lightmaps, the sky and lookup tables keep theirs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum TextureQuality {
    /// An eighth as wide and high (1/64 of the memory).
    VeryLow,
    /// A quarter as wide and high (1/16 of the memory).
    Low,
    /// Half as wide and high (a quarter of the memory).
    Medium,
    /// Their full size.
    #[default]
    High,
}

impl TextureQuality {
    /// How many of a texture's largest levels are left out: 0 (High) to 3 (Very Low).
    pub fn reduction(self) -> u32 {
        match self {
            TextureQuality::High => 0,
            TextureQuality::Medium => 1,
            TextureQuality::Low => 2,
            TextureQuality::VeryLow => 3,
        }
    }
}

/// How shadows' edges are filtered: as each light says, or every light the same way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ShadowFiltering {
    /// Each light's own (its Shadows: Hard, Soft or PCSS).
    #[default]
    PerLight,
    /// Every shadow sharp-edged: the cheapest (low-end phones).
    Hard,
    /// Every shadow evenly blurred (percentage-closer filtering), as wide as the softness.
    Soft,
    /// Every shadow contact-hardening (PCSS): sharp where it touches its caster, softer
    /// further away, sized by each light's Light Size.
    Pcss,
}

/// A project's graphics quality.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphicsSettings {
    /// The share of the screen's resolution the 3D view is drawn at (0.25 to 1).
    pub render_scale: f32,
    pub upscaler: Upscaler,
    /// DittoSR's sharpening (0 to 1).
    pub dittosr_sharpness: f32,
    pub shadows: ShadowQuality,
    /// How far from the camera directional shadows reach (meters).
    pub shadow_distance: f32,
    /// How many maps the sun's shadows are split into along the view (1 to 4): more keep
    /// them sharp both close up and far away.
    pub shadow_cascades: u32,
    /// Where the cascades split (0 to 1): 0 evenly along the shadow distance, 1 each twice
    /// as far as the last (logarithmic: sharp close up). Most look best at about 0.7.
    pub cascade_split: f32,
    /// How shadows' edges are filtered: as each light says, or every light the same way.
    pub shadow_filtering: ShadowFiltering,
    /// How wide soft shadows' edges are (0.25 to 4; 1 as drawn by default).
    pub shadow_softness: f32,
    /// How sharp textures are: their full size, or a half, a quarter or an eighth of it.
    pub texture_quality: TextureQuality,
    pub reflection_probes: bool,
    /// Objects hidden behind others aren't drawn (a frame or two late when they appear).
    pub occlusion_culling: bool,
    /// Transparent surfaces blend whatever order they're drawn in (weighted, blended):
    /// right where they cross or overlap a lot (foliage, smoke, glass behind glass), and no
    /// popping as the sort changes; a little less exact than sorting where they don't.
    pub order_independent_transparency: bool,
    /// Frames wait for the screen's refresh: no tearing, at most its rate. Off, the game
    /// runs as fast as it can.
    pub vsync: bool,
    /// Frame generation: images made between each two frames drawn (from both and the motion
    /// between them) shown before the later one: two, three or four times the frames on
    /// screen, a frame later, paced by the screen's refresh (as VSync is). Auto makes as many
    /// as bring the game up to the screen's refresh rate, none when it gets there itself.
    pub frame_generation: FrameGeneration,
    /// HDR output: highlights shown brighter than white, up to Peak Brightness, where the
    /// display and system allow it (otherwise SDR). The player only.
    pub hdr_output: HdrOutput,
    /// HDR output: how bright white is (the interface's, and the scene's up to its
    /// highlights), in nits. About 200 for a room; more in daylight.
    pub paper_white: f32,
    /// HDR output: how bright the brightest highlights are, in nits; 0: as bright as the
    /// display says it goes (1000 where it doesn't say). Never past what it says.
    pub peak_brightness: f32,
    /// The post-processing profile under every volume: what cameras show where no volume
    /// reaches (anti-aliasing and ambient occlusion included).
    pub post_profile: PostProfileRef,
    /// Screen-space subsurface scattering: materials with Subsurface have their light spread
    /// across the screen as far as it goes under them (only while one is in view, without
    /// MSAA). Off, their light wraps round instead.
    pub subsurface_scattering: bool,
    /// Light layers: lights light only the renderers on their layers (each light's and
    /// renderer's Light Layers). Off, every light lights everything.
    pub light_layers: bool,
    /// The light layers' names (8).
    pub light_layer_names: Vec<String>,
    /// Ray tracing: effects that can trace rays through the scene (reflections set to Ray
    /// Traced) do so. Off, they fall back to their screen-space methods. The scene's
    /// hierarchy for rays is built on another thread and kept as things move.
    pub ray_tracing: bool,
    /// Ray-traced sun shadows: with Ray Tracing on, on a GPU with ray-tracing hardware, the
    /// sun's shadows are traced through the scene: as soft as its Light Size, and as far as
    /// the view sees. Its cascades keep only what rays don't meet (skinned and transparent
    /// objects). Elsewhere, its cascades alone.
    pub ray_traced_shadows: bool,
}

/// A post-processing effect's setting a script set on a volume (`volume.bloom.intensity =
/// 0.5`): its path (`bloom.intensity`) and value.
#[derive(Clone, Debug, PartialEq)]
pub struct PostOverride {
    pub path: String,
    pub value: PostValue,
}

/// A value a script gives an effect's setting.
#[derive(Clone, Debug, PartialEq)]
pub enum PostValue {
    Bool(bool),
    Number(f32),
    /// A colour (0 to 1) or a vector.
    Vector([f32; 3]),
    /// One of a choice's names (`"High"`).
    Choice(String),
}

/// The light layers as a new project names them: the first "Default", the rest unnamed.
pub fn default_light_layer_names() -> Vec<String> {
    let mut names = vec![String::new(); LIGHT_LAYERS];
    names[0] = "Default".to_owned();
    names
}

/// How many light layers there are (a bit each of a `u8`).
pub const LIGHT_LAYERS: usize = 8;

impl GraphicsSettings {
    /// Light layer `i`'s name: its own, or "Light Layer i".
    pub fn light_layer_name(&self, i: usize) -> String {
        match self.light_layer_names.get(i) {
            Some(n) if !n.trim().is_empty() => n.clone(),
            _ => format!("Light Layer {i}"),
        }
    }
}

impl Default for GraphicsSettings {
    fn default() -> Self {
        GraphicsSettings {
            render_scale: 1.0,
            upscaler: Upscaler::Bilinear,
            dittosr_sharpness: 0.6,
            shadows: ShadowQuality::Medium,
            shadow_distance: 60.0,
            shadow_cascades: 3,
            cascade_split: 0.7,
            shadow_filtering: ShadowFiltering::PerLight,
            shadow_softness: 1.0,
            texture_quality: TextureQuality::High,
            reflection_probes: true,
            occlusion_culling: true,
            order_independent_transparency: false,
            vsync: false,
            frame_generation: FrameGeneration::Off,
            hdr_output: HdrOutput::Off,
            paper_white: 200.0,
            peak_brightness: 0.0,
            post_profile: PostProfileRef::default(),
            subsurface_scattering: true,
            light_layers: false,
            light_layer_names: default_light_layer_names(),
            ray_tracing: false,
            ray_traced_shadows: false,
        }
    }
}

impl GraphicsSettings {
    /// The render scale within its bounds.
    pub fn scale(&self) -> f32 {
        if self.render_scale.is_finite() {
            self.render_scale.clamp(0.25, 1.0)
        } else {
            1.0
        }
    }

    /// The sun's shadow cascades, within their bounds (1 to 4).
    pub fn cascades(&self) -> u32 {
        self.shadow_cascades.clamp(1, 4)
    }

    /// Where the cascades split, within its bounds (0 to 1).
    pub fn split(&self) -> f32 {
        if self.cascade_split.is_finite() {
            self.cascade_split.clamp(0.0, 1.0)
        } else {
            0.7
        }
    }

    /// How wide soft shadows' edges are, within its bounds (0.25 to 4).
    pub fn softness(&self) -> f32 {
        if self.shadow_softness.is_finite() {
            self.shadow_softness.clamp(0.25, 4.0)
        } else {
            1.0
        }
    }

    pub fn from_toml(text: &str) -> GraphicsSettings {
        toml::from_str(text).unwrap_or_default()
    }

    /// A graphics settings asset (`.ugraphics`).
    pub fn from_ron(text: &str) -> Result<GraphicsSettings, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }

    pub fn to_toml(&self) -> String {
        toml::to_string(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The inspector lists the upscalers as declared: from the plainest (square pixels) to the
    /// sharpest, smooth stretching still the default.
    #[test]
    fn upscalers_go_from_plainest_to_sharpest() {
        use bevy_reflect::{TypeInfo, Typed};
        let TypeInfo::Enum(info) = Upscaler::type_info() else {
            unreachable!("an enum")
        };
        assert_eq!(
            info.variant_names().to_vec(),
            ["Point", "Bilinear", "DittoSr"]
        );
        assert_eq!(Upscaler::default(), Upscaler::Bilinear);
    }

    /// Light layers: off in a new project, their names shown only while they're on; an
    /// unnamed one goes by its number.
    #[test]
    fn light_layers_are_off_and_named() {
        use crate::components::field_applies;
        let mut g = GraphicsSettings::default();
        assert!(!g.light_layers);
        assert_eq!(g.light_layer_names.len(), LIGHT_LAYERS);
        assert!(!field_applies(&g, "light_layer_names"));
        g.light_layers = true;
        assert!(field_applies(&g, "light_layer_names"));
        assert_eq!(g.light_layer_name(0), "Default");
        assert_eq!(g.light_layer_name(3), "Light Layer 3");
        g.light_layer_names[3] = "Characters".to_owned();
        assert_eq!(g.light_layer_name(3), "Characters");
        assert_eq!(g.light_layer_name(12), "Light Layer 12");
    }

    #[test]
    fn settings_read_back_with_their_defaults() {
        let g = GraphicsSettings {
            render_scale: 0.5,
            upscaler: Upscaler::DittoSr,
            ..Default::default()
        };
        assert_eq!(GraphicsSettings::from_toml(&g.to_toml()), g);
        assert_eq!(GraphicsSettings::from_ron(&g.to_ron()), Ok(g.clone()));
        let mut post = crate::components::PostProfile::default();
        post.bloom.intensity = 2.0;
        post.vignette.enabled = true;
        assert_eq!(
            crate::components::PostProfile::from_ron(&post.to_ron()),
            Ok(post)
        );
        assert_eq!(
            GraphicsSettings::from_toml("render_scale = 7.0").scale(),
            1.0
        );
        assert_eq!(
            GraphicsSettings::from_toml("render_scale = 0.1").scale(),
            0.25
        );
        assert_eq!(
            GraphicsSettings::from_toml("").shadows,
            ShadowQuality::Medium
        );
        assert!(!GraphicsSettings::default().vsync, "off unless asked for");
        let shadows = GraphicsSettings::from_toml(
            "shadow_cascades = 9\ncascade_split = -1.0\nshadow_softness = 10.0\nshadow_filtering = \"Pcss\"",
        );
        assert_eq!(
            (shadows.cascades(), shadows.split(), shadows.softness()),
            (4, 0.0, 4.0),
            "kept within their bounds"
        );
        assert_eq!(shadows.shadow_filtering, ShadowFiltering::Pcss);
        let d = GraphicsSettings::default();
        assert_eq!((d.cascades(), d.split(), d.softness()), (3, 0.7, 1.0));
        let s = SceneSettings::default();
        let text = ron::to_string(&s).unwrap_or_default();
        assert_eq!(ron::from_str::<SceneSettings>(&text).ok(), Some(s));
    }
}

/// A project's physics (Project Settings > Physics), which built games carry.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsSettings {
    /// Meters per second², down.
    pub gravity: glam::Vec3,
    /// Seconds between physics steps (0.02: 50 a second).
    pub fixed_timestep: f32,
    /// Steps run at most in one frame (when frames are slow), so a slow frame doesn't make
    /// the next slower.
    pub max_steps_per_frame: u32,
    /// The solver's iterations: more, stiffer stacks and joints, for more time.
    pub solver_iterations: u32,
    /// Which layers collide with which: entry `a` has bit `b` set when layer a meets layer b.
    pub layer_collisions: Vec<u32>,
    /// The physics material of colliders that name none (`.uphysmat`); empty: friction 0.6,
    /// no bounce.
    pub default_material: PhysicsMaterialRef,
    /// Whether the game runs the same every time it's given the same input.
    pub determinism: Determinism,
}

/// How far a game's simulation repeats itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum Determinism {
    /// As fast and smooth as it can: scripts' updates follow the frames.
    #[default]
    Off,
    /// The same input gives the same game on the same machine and build: everything (scripts'
    /// updates, animation, characters, physics) runs in fixed steps, input waiting for the
    /// next, and `math.random` starts from the same seed. For replays, simulations, tests.
    Local,
    /// As Local, and the same on every platform (Windows, Linux, macOS; x86 or ARM) running
    /// the same version: scripts' maths (`math.sin`…) computed the same way everywhere. For
    /// lockstep multiplayer and replays shared between players.
    CrossPlatform,
}

impl Determinism {
    pub const ALL: [Determinism; 3] = [
        Determinism::Off,
        Determinism::Local,
        Determinism::CrossPlatform,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Determinism::Off => "Disabled",
            Determinism::Local => "Local (same machine and build)",
            Determinism::CrossPlatform => "Cross-platform (every platform, same version)",
        }
    }

    /// Whether the game runs in fixed steps with input held for them (Local or more).
    pub fn lockstep(self) -> bool {
        self != Determinism::Off
    }
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        PhysicsSettings {
            gravity: glam::Vec3::new(0.0, -9.81, 0.0),
            fixed_timestep: 0.02,
            max_steps_per_frame: 8,
            solver_iterations: 4,
            layer_collisions: vec![u32::MAX; 32],
            default_material: PhysicsMaterialRef::default(),
            determinism: Determinism::Off,
        }
    }
}

impl PhysicsSettings {
    /// The layers layer `a` collides with, as a mask.
    pub fn mask(&self, a: u8) -> u32 {
        self.layer_collisions
            .get(a as usize)
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// Whether layers `a` and `b` collide (both must say so).
    pub fn collides(&self, a: u8, b: u8) -> bool {
        self.mask(a) & (1 << (b & 31)) != 0 && self.mask(b) & (1 << (a & 31)) != 0
    }

    /// Makes layers `a` and `b` collide or not (both ways).
    pub fn set_collides(&mut self, a: u8, b: u8, on: bool) {
        self.layer_collisions.resize(32, u32::MAX);
        let (a, b) = ((a & 31) as usize, (b & 31) as usize);
        if on {
            self.layer_collisions[a] |= 1 << b;
            self.layer_collisions[b] |= 1 << a;
        } else {
            self.layer_collisions[a] &= !(1 << b);
            self.layer_collisions[b] &= !(1 << a);
        }
    }

    /// The fixed timestep within sensible bounds.
    pub fn timestep(&self) -> f32 {
        if self.fixed_timestep.is_finite() {
            self.fixed_timestep.clamp(1.0 / 1000.0, 0.1)
        } else {
            0.02
        }
    }

    pub fn from_toml(text: &str) -> PhysicsSettings {
        toml::from_str(text).unwrap_or_default()
    }

    /// A physics settings asset (`.uphysics`).
    pub fn from_ron(text: &str) -> Result<PhysicsSettings, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }

    pub fn to_toml(&self) -> String {
        toml::to_string(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod physics_tests {
    use super::*;

    #[test]
    fn layers_collide_both_ways_or_not_at_all() {
        let mut p = PhysicsSettings::default();
        assert!(p.collides(3, 5));
        p.set_collides(3, 5, false);
        assert!(!p.collides(3, 5) && !p.collides(5, 3));
        assert!(p.collides(3, 3));
        p.set_collides(5, 3, true);
        assert!(p.collides(3, 5));
        assert_eq!(PhysicsSettings::from_toml(&p.to_toml()), p);
        assert_eq!(PhysicsSettings::from_ron(&p.to_ron()), Ok(p.clone()));
        assert_eq!(
            PhysicsSettings::from_toml("fixed_timestep = 5.0").timestep(),
            0.1
        );
    }
}
