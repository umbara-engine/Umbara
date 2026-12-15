//! The built-in components. Each derives `Reflect`, which is all the inspector needs to show
//! and edit it (fields in declaration order, named after the field), and serde, which is how
//! scenes are saved.
//!
//! A component with an `enabled: bool` field can be switched off (scripts,
//! renderers, lights, cameras): the inspector shows it as a checkbox in the component's title bar.

use bevy_reflect::Reflect;
use glam::{Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// An entity's name, shown in the hierarchy. Every entity has one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Name(pub String);

/// An entity's tag, for finding it from scripts (`Scene.find_with_tag("Player")`). Entities
/// without one are "Untagged".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag(pub String);

/// An entity's layer (0–31), by number: what cameras draw and, later, what collides with what.
/// Entities without one are on layer 0 ("Default").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layer(pub u8);

/// What an entity promises not to change while the game runs (the Inspector's **Static**),
/// so the engine can prepare it once: it doesn't move and its mesh renderer stays as it is.
/// Entities without it promise nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct StaticFlags {
    /// Its mesh is merged with its neighbours' that share its material when the game starts
    /// (static batching): far fewer things to draw.
    pub batching: bool,
    /// It hides what's behind it, for baked occlusion culling.
    pub occluder: bool,
    /// Baked occlusion culling leaves it out where it can't be seen from.
    pub occludee: bool,
    /// Its surfaces get a lightmap (Lighting > Bake Lightmaps): the light that bounced
    /// round the scene onto it, baked, instead of the sky's ambient light.
    pub lightmap: bool,
}

impl StaticFlags {
    /// Every promise.
    pub const ALL: StaticFlags = StaticFlags {
        batching: true,
        occluder: true,
        occludee: true,
        lightmap: true,
    };

    /// Whether it promises anything.
    pub fn any(self) -> bool {
        self != StaticFlags::default()
    }

    /// As the command line writes them: `all`, `none` or names joined by commas
    /// (`batching,occluder`).
    pub fn parse(text: &str) -> Result<StaticFlags, String> {
        let mut s = StaticFlags::default();
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "all" | "true" => s = StaticFlags::ALL,
                "none" | "false" => s = StaticFlags::default(),
                "batching" => s.batching = true,
                "occluder" => s.occluder = true,
                "occludee" => s.occludee = true,
                "lightmap" => s.lightmap = true,
                other => {
                    return Err(format!(
                        "no static flag {other:?} (batching, occluder, occludee, lightmap, all \
                         or none)"
                    ));
                }
            }
        }
        Ok(s)
    }
}

/// The tag of entities that have none.
pub const UNTAGGED: &str = "Untagged";

/// How many layers there are.
pub const LAYERS: usize = 32;

/// Marks an entity switched off: it and everything under it are
/// neither drawn nor run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inactive;

/// An entity's identity, stable across saving, loading and undo (hecs' own ids aren't).
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Reflect,
    Serialize,
    Deserialize,
)]
pub struct EntityId(pub u64);

/// Position, rotation and scale relative to the parent (or to the world, for a root).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Transform {
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Transform {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    pub fn from_position(position: Vec3) -> Self {
        Transform {
            position,
            ..Default::default()
        }
    }

    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.position)
    }

    /// Turns the transform so that its forward (-Z) points at `target`.
    pub fn looking_at(mut self, target: Vec3) -> Self {
        self.rotation = look_rotation(target - self.position).unwrap_or(self.rotation);
        self
    }
}

/// The rotation that turns forward (-Z) to `dir`, keeping up as close to +Y as it can.
pub fn look_rotation(dir: Vec3) -> Option<Quat> {
    let dir = dir.normalize_or_zero();
    if dir == Vec3::ZERO {
        return None;
    }
    let up = if dir.cross(Vec3::Y).length_squared() < 1e-6 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let right = dir.cross(up).normalize();
    let up = right.cross(dir);
    Some(Quat::from_mat3(&Mat3::from_cols(right, up, -dir)))
}

/// A colour, components from 0 to 1 (sRGB).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Color {
    pub const WHITE: Color = Color::rgb(1.0, 1.0, 1.0);

    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Color { r, g, b }
    }

    pub fn to_array(self) -> [f32; 3] {
        [self.r, self.g, self.b]
    }
}

impl Default for Color {
    fn default() -> Self {
        Color::WHITE
    }
}

/// A colour and its opacity, components from 0 to 1 (sRGB; alpha 0 transparent to 1 opaque):
/// what the interface's colours are.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const WHITE: Rgba = Rgba::rgb(1.0, 1.0, 1.0);

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Rgba { r, g, b, a }
    }

    /// Opaque.
    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Rgba { r, g, b, a: 1.0 }
    }

    pub const fn color(self) -> Color {
        Color::rgb(self.r, self.g, self.b)
    }

    pub fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Its colour with another opacity.
    pub const fn with_alpha(self, a: f32) -> Self {
        Rgba { a, ..self }
    }

    /// Each component multiplied by `o`'s (a tint).
    pub fn tinted(self, o: Rgba) -> Self {
        Rgba::new(self.r * o.r, self.g * o.g, self.b * o.b, self.a * o.a)
    }
}

impl Default for Rgba {
    fn default() -> Self {
        Rgba::WHITE
    }
}

impl From<Color> for Rgba {
    fn from(c: Color) -> Self {
        Rgba::rgb(c.r, c.g, c.b)
    }
}

macro_rules! asset_ref {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// Empty for none, a GUID for an asset file, `GUID#part` for a part of one (a mesh of a
        /// model) or `builtin:name` for what the engine ships with.
        #[derive(
            Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Reflect, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(s: impl Into<String>) -> Self {
                $name(s.into())
            }

            pub fn is_none(&self) -> bool {
                self.0.is_empty()
            }

            /// The asset file's GUID, without the part.
            pub fn guid(&self) -> &str {
                self.0.split('#').next().unwrap_or_default()
            }

            /// The part after `#`, if any.
            pub fn part(&self) -> Option<&str> {
                self.0.split_once('#').map(|(_, p)| p)
            }
        }
    };
}

asset_ref!(
    /// A mesh: one of [`BUILTIN_MESHES`], or a mesh of an imported model.
    MeshRef
);
asset_ref!(
    /// A texture: an image file, or an image inside a model.
    TextureRef
);
asset_ref!(
    /// A Luau script file.
    ScriptRef
);
asset_ref!(
    /// A terrain's data (`.uterrain`): its heights, splat map and layers.
    TerrainDataRef
);
asset_ref!(
    /// A vertex cache (`.pc2`): where a mesh's vertices are, sample by sample.
    VertexCacheRef
);
asset_ref!(
    /// A material (`.umat`), or the material of a mesh inside a model (`GUID#matN`).
    MaterialRef
);
asset_ref!(
    /// A render texture (`.urt`): an image a camera draws into, usable as a texture.
    RenderTextureRef
);
asset_ref!(
    /// A reflection probe's baked image (`.uprobe`).
    ProbeRef
);
asset_ref!(
    /// A prefab: entities saved as an asset (`.uprefab`), placed in scenes as instances.
    PrefabRef
);
asset_ref!(
    /// A scene's baked occlusion culling (`.uocc`): what's seen from where.
    OcclusionRef
);
asset_ref!(
    /// A scene's baked lightmaps (`.ulmap`): light that bounced round it.
    LightmapRef
);
asset_ref!(
    /// A scene's baked navmesh (`.unav`): where agents can walk.
    NavMeshRef
);
asset_ref!(
    /// A post-processing profile (`.upost`).
    PostProfileRef
);
asset_ref!(
    /// A physics material (`.uphysmat`): how a collider slides and bounces.
    PhysicsMaterialRef
);
asset_ref!(
    /// An audio clip: a sound file (`.wav`, `.ogg`, `.mp3`, `.flac`…).
    AudioClipRef
);
asset_ref!(
    /// A font file (`.ttf`, `.otf`) or font family (`.ufont`), for interface text; none: the
    /// engine's (Inter).
    FontRef
);
asset_ref!(
    /// A text style sheet (`.utextstyle`): styles, fonts and sprites rich text names.
    TextStyleRef
);
asset_ref!(
    /// A skeleton in a model (`GUID#sN`), with its bones' bind pose.
    SkinRef
);
asset_ref!(
    /// An animation clip (`.uanim`).
    AnimationClipRef
);
asset_ref!(
    /// An animator controller (`.uanimator`): states of clips and transitions between them.
    AnimatorRef
);

/// Plays an animator controller on the entity and its children: a state machine of clips,
/// moved by parameters scripts set (`self.animator`).
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Animator {
    pub enabled: bool,
    pub controller: AnimatorRef,
    /// 1 as made, 2 twice as fast.
    pub speed: f32,
    /// The clips' walk moves the entity (its root bone kept in place over it); with a
    /// Character Controller, as the character moves (sliding along walls, up steps).
    pub apply_root_motion: bool,
    /// The bone that carries root motion, by path; empty: the hips (or the topmost bone).
    pub root_bone: String,
    /// The clips are for another skeleton: bones matched by body part or name, rest poses
    /// compensated.
    pub retarget: bool,
    /// Plays in real time, whatever the time scale (a pause menu's animations).
    pub unscaled_time: bool,
}

impl Default for Animator {
    fn default() -> Self {
        Animator {
            enabled: true,
            controller: AnimatorRef::default(),
            speed: 1.0,
            apply_root_motion: false,
            root_bone: String::new(),
            retarget: false,
            unscaled_time: false,
        }
    }
}

/// Plays an animation clip on the entity and its children: its tracks' values over time.
/// A skinned mesh's skeleton: the Mesh Renderer's mesh moves with these bones, entities found
/// A mesh's morph targets (blend shapes) as this entity mixes them: a weight per target, 0
/// (not at all) to 1 (fully). Animations key them (`Blend Shapes.weights[0]`); placing a
/// model with morph targets sets it up.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct BlendShapes {
    pub weights: Vec<f32>,
}

/// by path (as animation tracks find theirs) under the entity `root_up` levels above this one
/// (the model's top entity). Placing a rigged model sets it up.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Skin {
    pub enabled: bool,
    pub skin: SkinRef,
    /// How many levels up the skeleton's root is.
    pub root_up: u32,
    /// Each bone, by names under the root: `"Hips/Spine/Chest"`.
    pub bones: Vec<String>,
}

impl Default for Skin {
    fn default() -> Self {
        Skin {
            enabled: true,
            skin: SkinRef::default(),
            root_up: 0,
            bones: Vec::new(),
        }
    }
}

/// Scripts play, stop and scrub it (`self.animation`).
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Animation {
    pub enabled: bool,
    pub clip: AnimationClipRef,
    /// Plays when the game starts (or the entity appears).
    pub play_on_start: bool,
    /// Starts over when it ends.
    pub looping: bool,
    /// 1 as made, 2 twice as fast.
    pub speed: f32,
    /// The clip's walk moves the entity (its root bone kept in place over it); with a
    /// Character Controller, as the character moves (sliding along walls, up steps).
    pub apply_root_motion: bool,
    /// The bone that carries root motion, by path; empty: the hips (or the topmost bone).
    pub root_bone: String,
    /// The clip is for another skeleton: bones matched by body part or name, rest poses
    /// compensated.
    pub retarget: bool,
    /// Plays in real time, whatever the time scale (a pause menu's animations).
    pub unscaled_time: bool,
}

impl Default for Animation {
    fn default() -> Self {
        Animation {
            enabled: true,
            clip: AnimationClipRef::default(),
            play_on_start: true,
            looping: true,
            speed: 1.0,
            apply_root_motion: false,
            root_bone: String::new(),
            retarget: false,
            unscaled_time: false,
        }
    }
}

/// Plays a sound: its clip, how loud and at what pitch, once or looping; spatial sounds come
/// from the entity, louder and panned as the listener nears and turns, others are heard
/// as they are. Scripts play, stop and pause it (`self.audio`).
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSource {
    pub enabled: bool,
    pub clip: AudioClipRef,
    /// 0 to 1.
    pub volume: f32,
    /// How fast it plays: 1 as recorded, 2 an octave up and twice as fast.
    pub pitch: f32,
    /// Starts over when it ends.
    pub looping: bool,
    /// Plays when the game starts (or the entity appears).
    pub play_on_start: bool,
    /// Silent, still playing.
    pub mute: bool,
    /// Decoded as it plays rather than all at once before: for long music and ambience (less
    /// memory, no wait before it starts).
    pub streaming: bool,
    /// Heard from where the entity is: quieter with distance, panned left and right.
    pub spatial: bool,
    /// Spatial sounds: full volume up to this distance, silent from the maximum (meters).
    pub min_distance: f32,
    pub max_distance: f32,
    /// The mix it goes through: its volume is the bus's too (an options menu's music and
    /// effects sliders).
    pub bus: AudioBus,
    /// Spatial sounds: muffled and quieter when colliders stand between them and the listener
    /// (on the listener's occlusion layers).
    pub occlusion: bool,
    /// How muffled it gets fully hidden (0 to 1; 1: a low rumble about a quarter as loud).
    pub occlusion_strength: f32,
    /// Spatial sounds: how much of it reaches the reverb of the Reverb Zones the listener is
    /// in (0 to 1).
    pub reverb_send: f32,
}

/// A part of the game's mix, with a volume of its own. Effects and voices pause while time
/// stands still (`Time.time_scale` 0: a pause menu); music and the interface go on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
pub enum AudioBus {
    #[default]
    Effects,
    Music,
    Voice,
    Interface,
}

impl AudioBus {
    pub const ALL: [AudioBus; 4] = [
        AudioBus::Effects,
        AudioBus::Music,
        AudioBus::Voice,
        AudioBus::Interface,
    ];

    /// Its name for scripts: "effects", "music", "voice", "interface".
    pub fn name(self) -> &'static str {
        match self {
            AudioBus::Effects => "effects",
            AudioBus::Music => "music",
            AudioBus::Voice => "voice",
            AudioBus::Interface => "interface",
        }
    }

    /// By its name (any case; "sfx" and "ui" too).
    pub fn named(name: &str) -> Option<AudioBus> {
        match name.to_ascii_lowercase().as_str() {
            "effects" | "sfx" => Some(AudioBus::Effects),
            "music" => Some(AudioBus::Music),
            "voice" => Some(AudioBus::Voice),
            "interface" | "ui" => Some(AudioBus::Interface),
            _ => None,
        }
    }

    /// Whether it pauses while time stands still.
    pub fn follows_time(self) -> bool {
        matches!(self, AudioBus::Effects | AudioBus::Voice)
    }
}

impl Default for AudioSource {
    fn default() -> Self {
        AudioSource {
            enabled: true,
            clip: AudioClipRef::default(),
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            play_on_start: true,
            mute: false,
            streaming: false,
            spatial: false,
            min_distance: 1.0,
            max_distance: 50.0,
            bus: AudioBus::Effects,
            occlusion: false,
            occlusion_strength: 1.0,
            reverb_send: 1.0,
        }
    }
}

/// Where a canvas is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum CanvasMode {
    /// Over the camera's image, filling the screen.
    #[default]
    Screen,
    /// In the world at its entity, facing the camera, as big as `pixels_per_unit` says (a
    /// name over a head, a health bar): under the screen's canvases.
    World,
}

/// How a screen canvas's reference pixels become the screen's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum CanvasScale {
    /// With the screen: the reference size fills it, by its width, its height or in between
    /// (`match_width_or_height`), so the interface keeps its proportions at any resolution.
    #[default]
    ScaleWithScreenSize,
    /// By a fixed factor: a reference pixel is `scale_factor` screen pixels at any
    /// resolution (more fits on a bigger screen).
    ConstantScale,
}

/// The root of a game's interface, drawn over the camera's image (screen space). Its UI
/// elements (children with a [`UiRect`]) are laid out in reference pixels, which become
/// screen pixels as `scale_mode` says (see [`Canvas::screen_scale`]). A world canvas is the
/// reference size, `pixels_per_unit` reference pixels to a meter, at its entity.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Canvas {
    pub enabled: bool,
    pub render_mode: CanvasMode,
    pub scale_mode: CanvasScale,
    /// The screen size the interface is designed for; a world canvas's own size.
    pub reference_width: f32,
    pub reference_height: f32,
    /// Scaling with the screen: by its width (0), its height (1), or in between.
    pub match_width_or_height: f32,
    /// A constant scale: screen pixels to a reference pixel.
    pub scale_factor: f32,
    /// Canvases with a higher order draw over the others.
    pub sort_order: i32,
    /// World canvases: reference pixels to a meter.
    pub pixels_per_unit: f32,
}

impl Default for Canvas {
    fn default() -> Self {
        Canvas {
            enabled: true,
            render_mode: CanvasMode::Screen,
            scale_mode: CanvasScale::ScaleWithScreenSize,
            reference_width: 1920.0,
            reference_height: 1080.0,
            match_width_or_height: 1.0,
            scale_factor: 1.0,
            sort_order: 0,
            pixels_per_unit: 100.0,
        }
    }
}

impl Canvas {
    /// Screen pixels to a reference pixel on a `screen` (pixels) of a screen canvas. Scaling
    /// with the screen, between matching its width and its height it blends their scales
    /// logarithmically (halfway on a screen twice as wide and half as tall: 1).
    pub fn screen_scale(&self, screen: [f32; 2]) -> f32 {
        match self.scale_mode {
            CanvasScale::ConstantScale => self.scale_factor.max(1e-3),
            CanvasScale::ScaleWithScreenSize => {
                let by = |s: f32, r: f32| if r > 0.0 { (s / r).max(1e-6) } else { 1.0 };
                let w = by(screen[0], self.reference_width);
                let h = by(screen[1], self.reference_height);
                let t = self.match_width_or_height.clamp(0.0, 1.0);
                (w.log2() + (h.log2() - w.log2()) * t).exp2()
            }
        }
    }
}

/// Where a UI element is, in its parent's rectangle (the canvas, or another element). Its
/// anchors are fractions of the parent from the top left (0, 0) to the bottom right (1, 1):
/// together, the element keeps its size and moves with that point; apart, it stretches
/// with the parent. `position` moves its pivot from where the anchors put it, `size` is its
/// size (added to the anchors' span when they're apart), in reference pixels.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiRect {
    pub anchor_min: glam::Vec2,
    pub anchor_max: glam::Vec2,
    /// The point of the element that `position` places (0.5, 0.5: its centre).
    pub pivot: glam::Vec2,
    pub position: glam::Vec2,
    pub size: glam::Vec2,
}

impl Default for UiRect {
    fn default() -> Self {
        UiRect {
            anchor_min: glam::Vec2::splat(0.5),
            anchor_max: glam::Vec2::splat(0.5),
            pivot: glam::Vec2::splat(0.5),
            position: glam::Vec2::ZERO,
            size: glam::Vec2::new(200.0, 60.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
    /// Both edges: a paragraph's lines but its last widened to the box.
    Justify,
}

/// What happens to text that doesn't fit its rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum TextOverflow {
    /// Drawn past it.
    #[default]
    Overflow,
    /// Lines below it left out.
    Truncate,
    /// Lines below it (and a line too long without wrapping) cut, ending in `…`.
    Ellipsis,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum TextVAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

/// Text in a UI element's rectangle.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiText {
    pub enabled: bool,
    pub text: String,
    /// The font; none: the engine's (Inter).
    pub font: FontRef,
    /// Reference pixels.
    pub font_size: f32,
    /// Its colour and opacity.
    pub color: Rgba,
    pub align: TextAlign,
    pub vertical_align: TextVAlign,
    /// Breaks lines at the rectangle's width.
    pub wrap: bool,
    /// Tags in the text style it (`<b>`, `<color=#fc0>`, `<size=150%>`…); off: shown as
    /// they are.
    pub rich_text: bool,
    /// Named styles, fonts and sprites its tags may use.
    pub style_sheet: TextStyleRef,
    /// A style of the sheet over all of it.
    pub style: String,
    pub overflow: TextOverflow,
    /// As big as fits the rectangle, between the smallest and biggest size.
    pub auto_size: bool,
    pub min_size: f32,
    pub max_size: f32,
    /// Extra space after each character and each space (hundredths of the font size),
    /// between lines (hundredths of a line), and after each paragraph (reference pixels).
    pub character_spacing: f32,
    pub word_spacing: f32,
    pub line_spacing: f32,
    pub paragraph_spacing: f32,
    /// Only this many characters shown (a typewriter); negative: all.
    pub visible_characters: i32,
}

impl Default for UiText {
    fn default() -> Self {
        UiText {
            enabled: true,
            text: "New Text".to_owned(),
            font: FontRef::default(),
            font_size: 32.0,
            color: Rgba::WHITE,
            align: TextAlign::Center,
            vertical_align: TextVAlign::Middle,
            wrap: true,
            rich_text: true,
            style_sheet: TextStyleRef::default(),
            style: String::new(),
            overflow: TextOverflow::Overflow,
            auto_size: false,
            min_size: 10.0,
            max_size: 72.0,
            character_spacing: 0.0,
            word_spacing: 0.0,
            line_spacing: 0.0,
            paragraph_spacing: 0.0,
            visible_characters: -1,
        }
    }
}

/// Text in the 3D world (a sign, a label over a character): sharp at any distance, behind
/// what's in front of it, with rich text, an outline and, if asked, always facing the camera.
/// Centred on its entity; its size in meters.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Text3D {
    pub enabled: bool,
    pub text: String,
    pub font: FontRef,
    /// Meters (about a capital's height and a half).
    pub font_size: f32,
    /// Its colour and opacity.
    pub color: Rgba,
    pub align: TextAlign,
    /// Lines break at this width (meters); 0: only where the text breaks them.
    pub max_width: f32,
    /// Extra space between lines (hundredths of a line).
    pub line_spacing: f32,
    pub rich_text: bool,
    pub style_sheet: TextStyleRef,
    pub outline: bool,
    pub outline_color: Rgba,
    /// Of what the glyphs' fields reach (0 to 1, a quarter of the font size at most).
    pub outline_width: f32,
    /// Turned towards the camera about its centre.
    pub face_camera: bool,
    /// Seen from behind too (mirrored).
    pub double_sided: bool,
}

impl Default for Text3D {
    fn default() -> Self {
        Text3D {
            enabled: true,
            text: "Text".to_owned(),
            font: FontRef::default(),
            font_size: 0.5,
            color: Rgba::WHITE,
            align: TextAlign::Center,
            max_width: 0.0,
            line_spacing: 0.0,
            rich_text: true,
            style_sheet: TextStyleRef::default(),
            outline: false,
            outline_color: Rgba::rgb(0.0, 0.0, 0.0),
            outline_width: 0.4,
            face_camera: false,
            double_sided: true,
        }
    }
}

/// Where an outline goes on an edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum OutlinePosition {
    Inside,
    #[default]
    Center,
    Outside,
}

/// How a gradient runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum GradientKind {
    /// Along a direction (its angle).
    #[default]
    Linear,
    /// Out from the middle.
    Radial,
}

/// What's behind an element shows through it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum BackgroundBlur {
    #[default]
    None,
    /// The game's picture behind, blurred (frosted: with saturation and a tint).
    Blur,
    /// Liquid glass: what's behind bent by its curved rim (pulled in from around it, its
    /// colours split), a little blurred, more saturated and tinted, the rim catching the light.
    Glass,
}

/// Effects on a UI element's image (its rounded rectangle) and text: a drop shadow, an
/// outline, a glow, an inner shadow, a gradient fill, and the game behind it blurred or seen
/// through glass. Text takes the shadow, outline, glow and gradient, sharp at any size.
/// Colours carry their opacity.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiEffects {
    pub enabled: bool,
    pub shadow: bool,
    pub shadow_color: Rgba,
    /// Reference pixels, right and down.
    pub shadow_offset: glam::Vec2,
    pub shadow_softness: f32,
    /// Grown by this (reference pixels) before softened (images).
    pub shadow_spread: f32,
    pub outline: bool,
    pub outline_color: Rgba,
    /// Reference pixels.
    pub outline_width: f32,
    /// On an image's edge: inside it, centred on it or outside it.
    pub outline_position: OutlinePosition,
    pub glow: bool,
    pub glow_color: Rgba,
    /// How far it reaches (reference pixels).
    pub glow_size: f32,
    /// Darkness along an image's inside edges (a pressed button, an inset well).
    pub inner_shadow: bool,
    pub inner_shadow_color: Rgba,
    pub inner_shadow_size: f32,
    /// The fill's colours and opacity along a gradient, times the image's colour (text:
    /// its glyphs').
    pub gradient: bool,
    pub gradient_colors: crate::curves::Gradient,
    pub gradient_kind: GradientKind,
    /// Linear: the direction it runs (degrees; 0 left to right, 90 top to bottom).
    pub gradient_angle: f32,
    pub background_blur: BackgroundBlur,
    /// How blurred what's behind is (reference pixels; glass looks best with a little).
    pub blur_radius: f32,
    /// What's behind's colourfulness (1 as it is; glass looks best above it).
    pub backdrop_saturation: f32,
    /// Over what's behind, as much as its opacity.
    pub tint_color: Rgba,
    /// Glass: how far its rim bends what's behind (reference pixels): above 0 it pulls in
    /// what's around it, below 0 it magnifies like a lens.
    pub refraction: f32,
    /// Glass: how wide its curved rim is (reference pixels).
    pub rim_width: f32,
    /// Glass: how far the colours split where it bends (0 none to 1).
    pub dispersion: f32,
    /// Glass: how brightly its rim catches the light (0 none to 1).
    pub highlight: f32,
    /// Glass: where the light comes from (degrees round from the right; 90 above).
    pub light_angle: f32,
}

impl Default for UiEffects {
    fn default() -> Self {
        UiEffects {
            enabled: true,
            shadow: true,
            shadow_color: Rgba::new(0.0, 0.0, 0.0, 0.5),
            shadow_offset: glam::Vec2::new(0.0, 4.0),
            shadow_softness: 8.0,
            shadow_spread: 0.0,
            outline: false,
            outline_color: Rgba::WHITE,
            outline_width: 2.0,
            outline_position: OutlinePosition::Center,
            glow: false,
            glow_color: Rgba::new(1.0, 0.8, 0.3, 0.8),
            glow_size: 12.0,
            inner_shadow: false,
            inner_shadow_color: Rgba::new(0.0, 0.0, 0.0, 0.5),
            inner_shadow_size: 8.0,
            gradient: false,
            gradient_colors: crate::curves::Gradient::between(
                Color::WHITE,
                Color::rgb(0.2, 0.2, 0.25),
            ),
            gradient_kind: GradientKind::Linear,
            gradient_angle: 90.0,
            background_blur: BackgroundBlur::None,
            blur_radius: 3.0,
            backdrop_saturation: 1.4,
            tint_color: Rgba::new(1.0, 1.0, 1.0, 0.08),
            refraction: 40.0,
            rim_width: 48.0,
            dispersion: 0.4,
            highlight: 0.8,
            light_angle: 135.0,
        }
    }
}

/// How a UI image covers its rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum UiImageType {
    /// The texture stretched over it.
    #[default]
    Simple,
    /// Nine slices: the texture's borders kept as they are, its middle stretched (panels and
    /// buttons of any size from one small texture).
    Sliced,
    /// The texture repeated at its size.
    Tiled,
    /// Part of it shown: a bar or a dial as full as `fill_amount` (health, cooldowns).
    Filled,
}

/// Which way a filled image fills.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum UiFillMethod {
    #[default]
    Horizontal,
    Vertical,
    /// Round its middle, like a clock's hand.
    Radial,
}

/// Where a filled image starts filling from: the side a bar grows from, or where a radial
/// fill starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum UiFillOrigin {
    #[default]
    Left,
    Right,
    Bottom,
    Top,
}

/// A UI element's picture: a texture over its rectangle (stretched, sliced, tiled or
/// partly filled), tinted by `color`; a plain colour without one.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiImage {
    pub enabled: bool,
    pub texture: TextureRef,
    /// Its tint (a plain colour without a texture) and opacity.
    pub color: Rgba,
    /// Rounded corners (reference pixels), for a plain colour.
    pub corner_radius: f32,
    /// It takes the pointer: the game doesn't get the clicks over it. Off for what's only
    /// shown (a crosshair, a frame), which the game's clicks go through.
    pub raycast_target: bool,
    pub image_type: UiImageType,
    /// Simple and Filled: the texture's proportions kept, centred in the rectangle.
    pub preserve_aspect: bool,
    /// Sliced: the texture's borders kept unstretched (its pixels).
    pub border_left: f32,
    pub border_right: f32,
    pub border_top: f32,
    pub border_bottom: f32,
    /// Sliced: the middle drawn too (off: only the frame).
    pub fill_center: bool,
    /// Sliced and Tiled: reference pixels a texture pixel takes (2: borders and tiles twice
    /// as big).
    pub pixel_scale: f32,
    pub fill_method: UiFillMethod,
    pub fill_origin: UiFillOrigin,
    /// Filled: how much shows, 0 none to 1 all.
    pub fill_amount: f32,
    /// Filled, radial: it fills clockwise (off: anticlockwise).
    pub fill_clockwise: bool,
}

impl Default for UiImage {
    fn default() -> Self {
        UiImage {
            enabled: true,
            texture: TextureRef::default(),
            color: Rgba::WHITE,
            corner_radius: 0.0,
            raycast_target: true,
            image_type: UiImageType::Simple,
            preserve_aspect: false,
            border_left: 0.0,
            border_right: 0.0,
            border_top: 0.0,
            border_bottom: 0.0,
            fill_center: true,
            pixel_scale: 1.0,
            fill_method: UiFillMethod::Horizontal,
            fill_origin: UiFillOrigin::Left,
            fill_amount: 1.0,
            fill_clockwise: true,
        }
    }
}

/// What a UI Line's points' numbers are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum UiLineSpace {
    /// Shares of its rectangle: (0, 0) its top left, (1, 1) its bottom right. The line
    /// stretches with it.
    #[default]
    Normalized,
    /// Reference pixels from its top left (y down).
    Pixels,
    /// Values between `data_min` (its bottom left) and `data_max` (its top right), y up: a
    /// chart's points as they are.
    Data,
}

/// What a UI Line fills.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum UiLineFill {
    #[default]
    None,
    /// Down to its rectangle's bottom edge: an area chart.
    Below,
    /// To `baseline` (in the points' space): above and below a zero line.
    Baseline,
    /// The shape the line closes round.
    Inside,
}

/// Lines in the interface: a polyline or a smooth curve through points, drawn in its
/// element's rectangle. Charts (points as data, a fill under them, a dot at each), graphs
/// scrolling as values come, paths, outlines, gauges' arcs, dashed guides.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiLine {
    pub enabled: bool,
    pub points: Vec<glam::Vec2>,
    /// What the points' numbers are: shares of the rectangle, reference pixels, or data
    /// between `data_min` and `data_max`.
    pub space: UiLineSpace,
    pub data_min: glam::Vec2,
    pub data_max: glam::Vec2,
    /// The last point joins the first.
    pub closed: bool,
    /// A smooth curve through the points instead of straight segments.
    pub smooth: bool,
    /// Reference pixels.
    pub width: f32,
    pub color: Rgba,
    /// Its colour along its length from `gradient` instead (times `color`'s opacity).
    pub use_gradient: bool,
    pub gradient: crate::curves::Gradient,
    /// Rounded ends (and dashes').
    pub round_caps: bool,
    /// Dashes this long with gaps this long between (reference pixels); 0: a solid line.
    pub dash_length: f32,
    pub dash_gap: f32,
    /// The part of its length drawn, from 0 to 1: a line drawing itself, a gauge's arc.
    pub trim_start: f32,
    pub trim_end: f32,
    pub fill: UiLineFill,
    pub fill_color: Rgba,
    /// Where `Baseline` fills to, in the points' space (y).
    pub baseline: f32,
    /// A dot at each point (of the points given, not of the curve between them).
    pub markers: bool,
    /// Its diameter (reference pixels).
    pub marker_size: f32,
    pub marker_color: Rgba,
}

impl Default for UiLine {
    fn default() -> Self {
        UiLine {
            enabled: true,
            points: vec![
                glam::Vec2::new(0.0, 0.8),
                glam::Vec2::new(0.33, 0.35),
                glam::Vec2::new(0.66, 0.6),
                glam::Vec2::new(1.0, 0.2),
            ],
            space: UiLineSpace::Normalized,
            data_min: glam::Vec2::ZERO,
            data_max: glam::Vec2::ONE,
            closed: false,
            smooth: false,
            width: 3.0,
            color: Rgba::WHITE,
            use_gradient: false,
            gradient: crate::curves::Gradient::between(
                Color::rgb(0.25, 0.6, 1.0),
                Color::rgb(1.0, 0.35, 0.3),
            ),
            round_caps: true,
            dash_length: 0.0,
            dash_gap: 6.0,
            trim_start: 0.0,
            trim_end: 1.0,
            fill: UiLineFill::None,
            fill_color: Rgba::new(1.0, 1.0, 1.0, 0.2),
            baseline: 0.0,
            markers: false,
            marker_size: 8.0,
            marker_color: Rgba::WHITE,
        }
    }
}

/// What an event passes to the function an [`EventCall`] calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum EventArgument {
    /// Nothing.
    #[default]
    None,
    /// The event's own value: a toggle's on or off, a slider's value, a field's text, a
    /// dropdown's option.
    EventValue,
    /// The call's *Bool Value*, *Number Value* or *Text Value*.
    Bool,
    Number,
    Text,
}

/// A function an event calls, set in the Inspector: of the scripts on an entity (none: the
/// element's own), called with an argument (`function(self, argument)`).
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct EventCall {
    pub target: EntityId,
    /// Which of its scripts (none: each one that has the function).
    pub script: ScriptRef,
    pub function: String,
    pub argument: EventArgument,
    pub bool_value: bool,
    pub number_value: f32,
    pub text_value: String,
}

/// The calls set for event `event` (`on_click`, `on_value_changed`, `on_submit`) on entity
/// `e`'s interface elements, in order.
pub fn event_calls(scene: &crate::Scene, e: hecs::Entity, event: &str) -> Vec<EventCall> {
    let mut out = Vec::new();
    match event {
        "on_click" => {
            if let Some(b) = scene.get::<UiButton>(e).filter(|b| b.enabled) {
                out.extend(b.on_click);
            }
        }
        "on_value_changed" => {
            if let Some(t) = scene.get::<UiToggle>(e).filter(|t| t.enabled) {
                out.extend(t.on_value_changed);
            }
            if let Some(s) = scene.get::<UiSlider>(e).filter(|s| s.enabled) {
                out.extend(s.on_value_changed);
            }
            if let Some(i) = scene.get::<UiInputField>(e).filter(|i| i.enabled) {
                out.extend(i.on_value_changed);
            }
            if let Some(d) = scene.get::<UiDropdown>(e).filter(|d| d.enabled) {
                out.extend(d.on_value_changed);
            }
        }
        "on_submit" => {
            if let Some(i) = scene.get::<UiInputField>(e).filter(|i| i.enabled) {
                out.extend(i.on_submit);
            }
        }
        _ => {}
    }
    out
}

/// Each list of [`EventCall`]s entity `e`'s components hold, to change.
pub fn event_lists_mut(
    world: &mut hecs::World,
    e: hecs::Entity,
    f: &mut dyn FnMut(&mut Vec<EventCall>),
) {
    if let Ok(mut b) = world.get::<&mut UiButton>(e) {
        f(&mut b.on_click);
    }
    if let Ok(mut t) = world.get::<&mut UiToggle>(e) {
        f(&mut t.on_value_changed);
    }
    if let Ok(mut s) = world.get::<&mut UiSlider>(e) {
        f(&mut s.on_value_changed);
    }
    if let Ok(mut i) = world.get::<&mut UiInputField>(e) {
        f(&mut i.on_value_changed);
        f(&mut i.on_submit);
    }
    if let Ok(mut d) = world.get::<&mut UiDropdown>(e) {
        f(&mut d.on_value_changed);
    }
}

/// Makes a UI element clickable: its scripts' `on_click` runs when it's clicked (and the
/// functions *On Click* names), and its image takes a colour for each state.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiButton {
    pub enabled: bool,
    /// Off: it doesn't react, and shows `disabled_color`.
    pub interactable: bool,
    pub normal_color: Rgba,
    pub hover_color: Rgba,
    pub pressed_color: Rgba,
    pub disabled_color: Rgba,
    /// Whether a ring is drawn round it while it has the focus from the keyboard or a
    /// gamepad (off: only `hover_color` shows the focus, or the game shows it its own way).
    pub focus_ring: bool,
    /// Functions of scripts it calls when clicked.
    pub on_click: Vec<EventCall>,
}

impl Default for UiButton {
    fn default() -> Self {
        UiButton {
            enabled: true,
            interactable: true,
            normal_color: Rgba::rgb(0.25, 0.25, 0.3),
            hover_color: Rgba::rgb(0.35, 0.35, 0.42),
            pressed_color: Rgba::rgb(0.18, 0.18, 0.22),
            disabled_color: Rgba::rgb(0.2, 0.2, 0.2),
            focus_ring: true,
            on_click: Vec::new(),
        }
    }
}

/// A check box in its element's rectangle (a square at its left; a child text labels it).
/// Clicking it flips `is_on`; its scripts' `on_value_changed(is_on)` runs.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiToggle {
    pub enabled: bool,
    pub interactable: bool,
    pub is_on: bool,
    pub box_color: Rgba,
    pub check_color: Rgba,
    /// Functions of scripts it calls when it changes.
    pub on_value_changed: Vec<EventCall>,
}

impl Default for UiToggle {
    fn default() -> Self {
        UiToggle {
            enabled: true,
            interactable: true,
            is_on: false,
            box_color: Rgba::rgb(0.25, 0.25, 0.3),
            check_color: Rgba::rgb(1.0, 1.0, 1.0),
            on_value_changed: Vec::new(),
        }
    }
}

/// A slider across its element's rectangle: dragging (or the arrow keys, focused) sets
/// `value` between `min` and `max`; its scripts' `on_value_changed(value)` runs.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSlider {
    pub enabled: bool,
    pub interactable: bool,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    /// Only whole numbers (a volume from 0 to 10…).
    pub whole_numbers: bool,
    pub track_color: Rgba,
    pub fill_color: Rgba,
    pub handle_color: Rgba,
    /// Functions of scripts it calls when it changes.
    pub on_value_changed: Vec<EventCall>,
}

impl Default for UiSlider {
    fn default() -> Self {
        UiSlider {
            enabled: true,
            interactable: true,
            value: 0.5,
            min: 0.0,
            max: 1.0,
            whole_numbers: false,
            track_color: Rgba::rgb(0.2, 0.2, 0.24),
            fill_color: Rgba::rgb(0.45, 0.4, 0.85),
            handle_color: Rgba::rgb(1.0, 1.0, 1.0),
            on_value_changed: Vec::new(),
        }
    }
}

/// A box to type text into: click it (or submit it, focused) and type; Enter ends it. Its
/// scripts' `on_value_changed(text)` runs as it changes, `on_submit(text)` on Enter.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiInputField {
    pub enabled: bool,
    pub interactable: bool,
    pub text: String,
    /// Shown, faint, while it's empty.
    pub placeholder: String,
    /// The font; none: the engine's (Inter).
    pub font: FontRef,
    /// Reference pixels.
    pub font_size: f32,
    pub text_color: Rgba,
    pub background: Rgba,
    /// The longest it can be (0: no limit).
    pub max_length: u32,
    /// Functions of scripts it calls as its text changes, and on Enter.
    pub on_value_changed: Vec<EventCall>,
    pub on_submit: Vec<EventCall>,
}

impl Default for UiInputField {
    fn default() -> Self {
        UiInputField {
            enabled: true,
            interactable: true,
            text: String::new(),
            placeholder: "Enter text…".to_owned(),
            font: FontRef::default(),
            font_size: 28.0,
            text_color: Rgba::rgb(1.0, 1.0, 1.0),
            background: Rgba::rgb(0.15, 0.15, 0.18),
            max_length: 0,
            on_value_changed: Vec::new(),
            on_submit: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum LayoutDirection {
    Horizontal,
    #[default]
    Vertical,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum LayoutAlign {
    #[default]
    Start,
    Center,
    End,
    /// Children fill the cross direction (a vertical list's width).
    Stretch,
}

/// Lays its element's children out in a row or a column, one after another with `spacing`
/// between them, inside `padding`; their UI Rects' sizes count, their anchors and positions
/// don't.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiLayout {
    pub enabled: bool,
    pub direction: LayoutDirection,
    /// Reference pixels.
    pub spacing: f32,
    pub padding: f32,
    /// Where children sit across the direction.
    pub align: LayoutAlign,
}

impl Default for UiLayout {
    fn default() -> Self {
        UiLayout {
            enabled: true,
            direction: LayoutDirection::Vertical,
            spacing: 10.0,
            padding: 10.0,
            align: LayoutAlign::Stretch,
        }
    }
}

/// Shows its element's children through its rectangle, scrolled by the wheel (or a drag):
/// what goes past it is cut off.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiScroll {
    pub enabled: bool,
    pub vertical: bool,
    pub horizontal: bool,
    /// How far it's scrolled (reference pixels).
    pub offset: glam::Vec2,
}

impl Default for UiScroll {
    fn default() -> Self {
        UiScroll {
            enabled: true,
            vertical: true,
            horizontal: false,
            offset: glam::Vec2::ZERO,
        }
    }
}

/// Ground: the heights and painted layers of its data (`.uterrain`), from the entity's
/// position (its corner) along x and z. Terrains side by side are one ground: brushes and
/// scripts edit across them, and their edges stay together.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Terrain {
    pub enabled: bool,
    pub data: TerrainDataRef,
    pub cast_shadows: bool,
    /// Things stand on it, roll and collide with it (a heightfield collider).
    pub collider: bool,
}

impl Default for Terrain {
    fn default() -> Self {
        Terrain {
            enabled: true,
            data: TerrainDataRef::default(),
            cast_shadows: true,
            collider: true,
        }
    }
}

/// Cuts everything under it (its children, all the way down) to its shape: its rectangle,
/// with its UI Image's *Corner Radius* (a circle when that's half its size), its edge
/// softened by *Softness*. What's cut away isn't drawn and doesn't take the pointer. A mask
/// inside another is cut to both rectangles, and to the nearest rounded or soft shape.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiMask {
    pub enabled: bool,
    /// Its own UI Image is drawn (off: it only shapes the mask).
    pub show_mask_graphic: bool,
    /// How far in from its edge what it shows fades in (reference pixels; 0: a sharp edge).
    pub softness: f32,
}

impl Default for UiMask {
    fn default() -> Self {
        UiMask {
            enabled: true,
            show_mask_graphic: true,
            softness: 0.0,
        }
    }
}

/// Fades, and turns off the pointer and keyboard for, everything under it (itself
/// included): a menu fading in, a panel that can't be used while another shows.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiGroup {
    pub enabled: bool,
    /// Multiplies what's under it's opacity.
    pub alpha: f32,
    /// Its buttons, toggles, sliders… can be used.
    pub interactable: bool,
    /// It takes the pointer at all (off: clicks go through to what's behind, or the game).
    pub blocks_pointer: bool,
    /// Groups above it don't count.
    pub ignore_parent_groups: bool,
}

impl Default for UiGroup {
    fn default() -> Self {
        UiGroup {
            enabled: true,
            alpha: 1.0,
            interactable: true,
            blocks_pointer: true,
            ignore_parent_groups: false,
        }
    }
}

/// A choice from a list that opens under it when clicked. `on_value_changed(index)` tells
/// its scripts (from 1).
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct UiDropdown {
    pub enabled: bool,
    pub interactable: bool,
    pub options: Vec<String>,
    /// The option chosen, from 1 (0: none).
    pub value: u32,
    pub font: FontRef,
    pub font_size: f32,
    pub text_color: Rgba,
    pub background: Rgba,
    /// The list's background, and its option under the pointer (or the keys).
    pub list_color: Rgba,
    pub highlight_color: Rgba,
    /// Functions of scripts it calls when another option is chosen.
    pub on_value_changed: Vec<EventCall>,
}

impl Default for UiDropdown {
    fn default() -> Self {
        UiDropdown {
            enabled: true,
            interactable: true,
            options: vec!["Option A".into(), "Option B".into(), "Option C".into()],
            value: 1,
            font: FontRef::default(),
            font_size: 28.0,
            text_color: Rgba::rgb(0.1, 0.1, 0.12),
            background: Rgba::rgb(0.92, 0.92, 0.94),
            list_color: Rgba::rgb(0.98, 0.98, 1.0),
            highlight_color: Rgba::rgb(0.75, 0.85, 1.0),
            on_value_changed: Vec::new(),
        }
    }
}

/// Where sounds are heard from (usually the main camera): spatial sounds are panned and
/// attenuated from its position and facing. The first enabled one in the scene counts.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioListener {
    pub enabled: bool,
    /// How spatial sounds are placed around it: panned between the left and right speakers,
    /// or rendered binaurally for headphones (HRTF: heard ahead, behind, above).
    pub spatialization: Spatialization,
    /// The layers whose colliders muffle the sounds behind them (sources with Occlusion).
    pub occlusion_mask: u32,
}

impl Default for AudioListener {
    fn default() -> Self {
        AudioListener {
            enabled: true,
            spatialization: Spatialization::Panning,
            occlusion_mask: u32::MAX,
        }
    }
}

/// Reverberation where the listener is: a box or a sphere (on its entity: moved, turned and
/// scaled with it) inside which spatial sounds are heard with its reverb, fading in over its
/// blend distance outside. Where zones overlap, those of higher priority blend over those of
/// lower (see [`ReverbZone::weight`]).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ReverbZone {
    pub enabled: bool,
    /// The kind of place, which gives its room size and damping (Custom: as set below).
    pub preset: ReverbPreset,
    /// Custom: how big the place sounds (0 to 1: how long its echoes last)…
    pub room_size: f32,
    /// …and how dull its echoes are (0 to 1).
    pub damping: f32,
    /// How much of the reverb is heard (0 to 1).
    pub wet: f32,
    /// Zones with a higher priority blend over those with a lower one.
    pub priority: f32,
    /// Its shape, its size (box) or radius (sphere)…
    pub shape: VolumeShape,
    pub size: Vec3,
    pub radius: f32,
    /// …and how far outside it it fades in (meters; 0: only inside).
    pub blend_distance: f32,
}

impl Default for ReverbZone {
    fn default() -> Self {
        ReverbZone {
            enabled: true,
            preset: ReverbPreset::Room,
            room_size: 0.6,
            damping: 0.5,
            wet: 0.35,
            priority: 0.0,
            shape: VolumeShape::Box,
            size: Vec3::splat(10.0),
            radius: 5.0,
            blend_distance: 2.0,
        }
    }
}

impl ReverbZone {
    /// Its room size and damping, by its preset (or its own, Custom).
    pub fn room_and_damping(&self) -> (f32, f32) {
        self.preset
            .room_and_damping()
            .unwrap_or((self.room_size, self.damping))
    }

    /// How much it counts for a listener at `at` (it on an entity at `world`): 1 inside,
    /// fading to 0 at its blend distance outside (as the inverse square of the way in, like
    /// a local post-processing volume).
    pub fn weight(&self, world: Mat4, at: Vec3) -> f32 {
        let d = crate::volume::shape_distance(self.shape, self.size, self.radius, world, at);
        if d <= 0.0 {
            return 1.0;
        }
        let blend = self.blend_distance.max(0.0);
        if !d.is_finite() || d >= blend {
            return 0.0;
        }
        1.0 - (d * d) / (blend * blend)
    }
}

/// The kinds of place a Reverb Zone sounds like.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
pub enum ReverbPreset {
    /// Its own room size and damping.
    Custom,
    /// A furnished room: short, soft echoes.
    #[default]
    Room,
    /// Tiles: short, bright echoes.
    Bathroom,
    /// A concert hall, a church: long echoes.
    Hall,
    /// Rock: long, bright echoes.
    Cave,
    /// A street, a courtyard: a short, dull slap back.
    Outdoors,
}

impl ReverbPreset {
    /// Its room size and damping (none: Custom).
    pub fn room_and_damping(self) -> Option<(f32, f32)> {
        match self {
            ReverbPreset::Custom => None,
            ReverbPreset::Room => Some((0.6, 0.5)),
            ReverbPreset::Bathroom => Some((0.7, 0.1)),
            ReverbPreset::Hall => Some((0.85, 0.35)),
            ReverbPreset::Cave => Some((0.92, 0.2)),
            ReverbPreset::Outdoors => Some((0.3, 0.8)),
        }
    }
}

/// How spatial sounds are placed around the listener.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
pub enum Spatialization {
    /// Louder in the ear (speaker) the sound is on: for speakers.
    #[default]
    Panning,
    /// A model of the head (each ear's delay and shadow, the outer ear's and shoulder's
    /// echoes): sounds come from around, above and behind. For headphones.
    Hrtf,
}

/// Ties an entity of a prefab instance to the entity it comes from in the prefab, and says
/// what the instance changed (its overrides), which updates of the prefab leave alone.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct PrefabLink {
    pub prefab: PrefabRef,
    /// The entity's id inside the prefab.
    pub source: EntityId,
    /// The instance's top entity.
    pub root: bool,
    /// What differs from the prefab: `Mesh Renderer.color.r`, `name`, `active`, and
    /// `+Light` / `-Light` for components added or removed.
    pub overrides: Vec<String>,
}

/// The meshes every project has: their reference and their name. The cube and sphere are one
/// unit across, the plane ten; the capsule and cylinder one across and two tall (as a capsule
/// collider is); the impostor card two across (the Impostor shader turns it to the camera).
pub const BUILTIN_MESHES: [(&str, &str); 6] = [
    ("builtin:cube", "Cube"),
    ("builtin:sphere", "Sphere"),
    ("builtin:capsule", "Capsule"),
    ("builtin:cylinder", "Cylinder"),
    ("builtin:plane", "Plane"),
    ("builtin:impostor", "Impostor Card"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum Projection {
    #[default]
    Perspective,
    Orthographic,
}

/// What a camera's image starts from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ClearFlags {
    /// The scene's sky.
    #[default]
    Skybox,
    /// The camera's background colour.
    SolidColor,
    /// What cameras drawn before left, with the depth cleared: to draw on top (a weapon, a
    /// HUD in 3D).
    DepthOnly,
    /// What cameras drawn before left, depth included.
    Nothing,
}

/// What the game is seen through. Every enabled camera draws, the lower `depth` first, into
/// its part of the screen (`viewport_*`, from 0 to 1) or into its render texture.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    pub enabled: bool,
    pub projection: Projection,
    /// Vertical, in degrees.
    pub field_of_view: f32,
    /// Half the view's height in world units, for orthographic cameras.
    pub orthographic_size: f32,
    pub near: f32,
    pub far: f32,
    pub clear_flags: ClearFlags,
    pub background: Color,
    /// The layers it sees, one bit per layer (all by default).
    pub culling_mask: u32,
    /// Drawing order: lower first.
    pub depth: f32,
    /// Multisample anti-aliasing of opaque objects' edges (with any of the below, or alone).
    pub msaa: crate::settings::Msaa,
    /// How it smooths the stairs along edges: its own (a camera's, not a place's, as TAA
    /// builds on its earlier frames), whatever volumes reach it.
    pub anti_aliasing: crate::settings::AntiAliasing,
    /// TAA: how much of each frame is the earlier ones (0.5 to 0.97). More is smoother and
    /// steadier; less leaves shorter trails behind what moves.
    pub taa_history: f32,
    /// TAA: how far the earlier frames may stray from what's around each pixel now (0.5 to
    /// 2). Less cuts trails and ghosts sooner; more keeps fine detail steadier.
    pub taa_clip: f32,
    /// Whether volumes finish its image (post-processing, ambient occlusion, screen-space
    /// reflections).
    pub post_processing: bool,
    /// Leaves out what the scene's baked occlusion culling says can't be seen from where it
    /// is.
    pub occlusion_culling: bool,
    /// The layers whose volumes reach it, one bit per layer (all by default).
    pub volume_mask: u32,
    /// Where its lens is focused (meters): what depth of field focuses on when its volume
    /// takes the focus from the camera (*Focus Distance Mode* Camera). Animate it to pull
    /// focus from shot to shot.
    pub focus_distance: f32,
    pub viewport_x: f32,
    pub viewport_y: f32,
    pub viewport_width: f32,
    pub viewport_height: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            enabled: true,
            projection: Projection::Perspective,
            field_of_view: 60.0,
            orthographic_size: 5.0,
            near: 0.1,
            far: 1000.0,
            clear_flags: ClearFlags::Skybox,
            background: Color::rgb(0.19, 0.30, 0.47),
            culling_mask: u32::MAX,
            depth: 0.0,
            anti_aliasing: crate::settings::AntiAliasing::Smaa,
            taa_history: 0.9,
            taa_clip: 1.25,
            msaa: crate::settings::Msaa::Off,
            post_processing: true,
            occlusion_culling: true,
            volume_mask: u32::MAX,
            focus_distance: 10.0,
            viewport_x: 0.0,
            viewport_y: 0.0,
            viewport_width: 1.0,
            viewport_height: 1.0,
        }
    }
}

/// Where a camera draws when it isn't the screen: a render texture.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraTarget {
    pub texture: RenderTextureRef,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum LightKind {
    #[default]
    Directional,
    Point,
    Spot,
    /// A rectangle (its Area Size) shining from its front (the entity's forward): soft light
    /// and long, soft highlights, as from a window, a screen or a softbox.
    Area,
    /// A disc (an ellipse as wide and high as its Area Size) shining from its front: soft
    /// light and round highlights, as from a round softbox, a lamp's diffuser or a ceiling
    /// light. Its brightness counts as an area light's.
    Disc,
    /// A tube along the entity's right, its Area Size's width long and its height across,
    /// shining all round: a fluorescent tube, a neon or a strip light. Its intensity counts
    /// as a point light's, spread along its length.
    Tube,
    /// A spot light whose beam is a rectangle, hard-edged: its Spot Angle up and down, as
    /// much wider across as its Area Size's width is to its height. A projector, a light
    /// through a doorway.
    Pyramid,
    /// Light along the entity's forward as a directional light's (it doesn't fade with
    /// distance), only within a box its Area Size wide and high and its Range deep: sunlight
    /// through one window, a rim light kept to one character.
    Box,
}

impl LightKind {
    /// Whether it's one of the area lights (rectangle, disc or tube): sized by its Area Size,
    /// shadowed from its middle and as wide as it.
    pub fn is_area(self) -> bool {
        matches!(self, LightKind::Area | LightKind::Disc | LightKind::Tube)
    }
}

/// How a light's shadows look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ShadowType {
    None,
    /// Sharp edges: the cheapest.
    Hard,
    /// Evenly blurred edges.
    #[default]
    Soft,
    /// Contact-hardening (PCSS): sharp where the shadow touches its caster, softer further
    /// away, as real shadows; sized by `light_size`.
    Pcss,
}

/// A light. Directional lights shine along the entity's forward (-Z), as do spot lights,
/// from the entity; point lights shine all around it.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Light {
    pub enabled: bool,
    pub kind: LightKind,
    pub color: Color,
    pub intensity: f32,
    /// How far point, spot and area lights reach (meters); a box light's depth.
    pub range: f32,
    /// Spot lights: the cone's full angle, and the inner one where it starts to fade
    /// (degrees).
    pub spot_angle: f32,
    pub inner_spot_angle: f32,
    pub shadows: ShadowType,
    /// How dark the shadows are (0 to 1).
    pub shadow_strength: f32,
    /// Pushes shadows away from surfaces, against acne (dark stripes on lit faces).
    pub shadow_bias: f32,
    pub shadow_normal_bias: f32,
    /// The light's size, for PCSS: an angle in degrees for directional lights (1.5 by default,
    /// softer than the real sun's 0.5 as games like it), a radius in meters for the rest.
    pub light_size: f32,
    /// Contact shadows (a light with shadows): small shadows its shadow maps miss, where
    /// things touch the ground and in small details, traced over the screen. Up to four
    /// lights in view have them (directional ones first, then the nearest).
    pub contact_shadows: bool,
    /// How far they reach, in meters.
    pub contact_shadow_length: f32,
    /// An area light's size in meters: a rectangle's or a disc's width (along the entity's
    /// right) and height (its up); a tube's length (along its right) and thickness.
    pub area_size: glam::Vec2,
    /// With Light Layers on in the graphics settings: the light layers it lights (a bit each,
    /// of 8). Only renderers on one of them are lit by it, and cast its shadows.
    pub light_layers: u8,
    /// The picture it shines through (its cookie): a spot's or pyramid's slide across its
    /// beam, a rectangle's or disc's glow (a window, a softbox), a box's face, a directional
    /// light's pattern repeated across the world (clouds' shadows). Point and tube lights have
    /// none. Its colours tint the light; black stops it.
    pub cookie: TextureRef,
    /// A directional light's cookie: the meters it covers before it repeats.
    pub cookie_size: glam::Vec2,
}

impl Default for Light {
    fn default() -> Self {
        Light {
            enabled: true,
            kind: LightKind::Directional,
            color: Color::rgb(1.0, 0.96, 0.84),
            intensity: 1.0,
            range: 10.0,
            spot_angle: 30.0,
            inner_spot_angle: 21.0,
            shadows: ShadowType::Soft,
            shadow_strength: 1.0,
            shadow_bias: 0.05,
            shadow_normal_bias: 0.4,
            light_size: 1.5,
            contact_shadows: false,
            contact_shadow_length: 0.4,
            area_size: glam::Vec2::ONE,
            light_layers: 1,
            cookie: TextureRef::default(),
            cookie_size: glam::Vec2::splat(10.0),
        }
    }
}

/// The order the Inspector shows an entity's components in (after Transform, always first):
/// their names; those missing from it after the rest, in the registry's order. Kept by the
/// editor (Move Up, Move Down, Add Component).
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ComponentOrder {
    pub names: Vec<String>,
}

/// Where a volume reaches: everywhere, or around its entity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum VolumeMode {
    /// Every camera, wherever it is.
    #[default]
    Global,
    /// Cameras inside its shape, and near it within the blend distance.
    Local,
}

/// Which way a wind zone blows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum WindZoneMode {
    /// Everywhere, along its entity's forward.
    #[default]
    Directional,
    /// Out from its entity, fading to nothing at its radius.
    Spherical,
}

/// Wind: plants with the Vegetation shader bend and flutter in it (and any shader's vertex
/// function reads it, `in.wind`). The zones reaching a plant add up where it stands.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct WindZone {
    pub enabled: bool,
    pub mode: WindZoneMode,
    /// Spherical: how far it reaches (meters).
    pub radius: f32,
    /// How hard it blows (1 a fresh breeze).
    pub main: f32,
    /// How gusty it is: leaves and twigs shaken at random.
    pub turbulence: f32,
    /// How much its strength swells and drops (0 to 1 of it), and how often (times a second).
    pub pulse_magnitude: f32,
    pub pulse_frequency: f32,
}

impl Default for WindZone {
    fn default() -> Self {
        WindZone {
            enabled: true,
            mode: WindZoneMode::Directional,
            radius: 20.0,
            main: 1.0,
            turbulence: 1.0,
            pulse_magnitude: 0.5,
            pulse_frequency: 0.1,
        }
    }
}

impl WindZone {
    /// How hard it blows `seconds` in: its strength, swelling and dropping with its pulses.
    pub fn strength_at(&self, seconds: f32) -> f32 {
        let pulse = (seconds * self.pulse_frequency * std::f32::consts::TAU).sin();
        self.main * (1.0 + self.pulse_magnitude.clamp(0.0, 1.0) * pulse)
    }
}

/// A local volume's shape, on its entity (moved, turned and scaled with it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum VolumeShape {
    #[default]
    Box,
    Sphere,
}

/// A post-processing volume: a profile that finishes the image of the cameras it reaches.
/// Volumes blend over the graphics settings' default profile, the lower priority first;
/// local ones by how close the camera is (see [`crate::volume`]).
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Volume {
    pub enabled: bool,
    pub mode: VolumeMode,
    /// The profile (`.upost`); empty: the graphics settings' default one.
    pub profile: PostProfileRef,
    /// How much it counts (0 to 1).
    pub weight: f32,
    /// Volumes with a higher priority blend over those with a lower one.
    pub priority: f32,
    /// Local volumes: their shape, its size (box) or radius (sphere)…
    pub shape: VolumeShape,
    pub size: Vec3,
    pub radius: f32,
    /// …and how far outside it they fade in (meters; 0: only inside).
    pub blend_distance: f32,
    /// What scripts set on its profile's effects (`volume.bloom.intensity = 0.5`), for this
    /// volume alone: the profile asset and other volumes using it stay as they are. Only
    /// while the game runs.
    #[reflect(ignore)]
    #[serde(skip)]
    pub overrides: Vec<crate::settings::PostOverride>,
}

impl Default for Volume {
    fn default() -> Self {
        Volume {
            enabled: true,
            mode: VolumeMode::Global,
            profile: PostProfileRef::default(),
            weight: 1.0,
            priority: 0.0,
            shape: VolumeShape::Box,
            size: Vec3::splat(10.0),
            radius: 5.0,
            blend_distance: 2.0,
            overrides: Vec::new(),
        }
    }
}

/// A post-processing profile (`.upost`): one section per effect, each on or off on its own.
/// Volumes hold one; the graphics settings name the one under them all. Where no volume turns
/// an effect on, it leaves the image as it is (tonemapping off: clipped at white; ambient
/// occlusion off: none).
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct PostProfile {
    pub tonemapping: TonemappingEffect,
    pub exposure: ExposureEffect,
    /// Each area of the image brought towards a mid grey: shade lifted, glare tamed.
    pub local_exposure: LocalExposureEffect,
    pub bloom: BloomEffect,
    pub color_adjustments: ColorAdjustments,
    /// Lift, gamma and gain, a channel mixer, a hue shift and curves.
    pub color_grading: ColorGradingEffect,
    pub vignette: VignetteEffect,
    /// Colour fringes towards the edges, as a cheap lens makes.
    pub chromatic_aberration: ChromaticAberrationEffect,
    pub ambient_occlusion: AmbientOcclusionEffect,
    /// Screen-space global illumination: light bouncing off what's on screen onto what's
    /// near it (a red wall tinting the floor).
    pub global_illumination: GlobalIlluminationEffect,
    /// Screen-space reflections.
    pub reflections: ReflectionsEffect,
    pub depth_of_field: DepthOfFieldEffect,
    pub motion_blur: MotionBlurEffect,
    /// Contrast adaptive sharpening.
    pub sharpening: SharpeningEffect,
    /// Fog lit by the sun (shafts of light between things) and the sky.
    pub volumetric_fog: VolumetricFogEffect,
    /// The sun's light streaming across the screen around what's in front of it.
    pub god_rays: GodRaysEffect,
    /// The project's own effects: materials made with post-processing shaders, applied in
    /// order. Volumes fade them in by their weight.
    #[reflect(ignore)]
    pub custom: Vec<CustomEffect>,
    /// The effects (their fields' names, `ambient_occlusion`) this profile has but turns
    /// off: a volume using it fades them out of what's under it. An effect that's off and not
    /// here isn't the profile's, and the volume leaves it as it is.
    #[reflect(ignore)]
    pub turned_off: Vec<String>,
}

/// A post-processing shader's material over the image, at a strength (0: the image as it
/// was, 1: the effect's).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomEffect {
    pub enabled: bool,
    pub material: MaterialRef,
    pub intensity: f32,
}

impl Default for CustomEffect {
    fn default() -> Self {
        CustomEffect {
            enabled: true,
            material: MaterialRef::default(),
            intensity: 1.0,
        }
    }
}

/// Fog that light passes through: the sun lights it where it reaches (shafts of light where
/// it shines between things, through its shadows), the sky everywhere, and point and spot
/// lights round them. Thick at `base_height`, thinning above it.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct VolumetricFogEffect {
    pub enabled: bool,
    /// How thick, per meter, at the base height.
    pub density: f32,
    pub base_height: f32,
    /// How fast it thins above the base height (per meter).
    pub height_falloff: f32,
    /// How it scatters light: 0 evenly, towards 1 mostly forward (bright looking towards
    /// the sun or a lamp), negative backwards.
    pub anisotropy: f32,
    pub tint: Color,
    /// How much the sky lights it.
    pub sky_light: f32,
    /// How much point and spot lights light it (0: only the sun and sky).
    pub local_lights: f32,
    /// How far from the camera it's drawn (meters).
    pub max_distance: f32,
    /// How finely it's worked out (its grid of froxels): Low 16-pixel tiles by 32 slices,
    /// Medium 16 by 64, High 8 by 64.
    pub quality: crate::settings::QualityLevel,
}

/// God rays: shafts of the sun's light (the first directional light) streaming out across
/// the screen from behind what's in front of it: trees, buildings, clouds' edges. Made from
/// the bright sky on screen, so cheap, and only while the sun is on or near the screen.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct GodRaysEffect {
    pub enabled: bool,
    pub intensity: f32,
    /// How bright the sky must be to light shafts (lower: more of the sky does).
    pub threshold: f32,
    /// The share of the way to the sun the shafts reach (0 to 1).
    pub ray_length: f32,
    /// How fast they fade along their length (closer to 1: longer).
    pub decay: f32,
    /// Samples along each: Low 32, Medium 64, High 96.
    pub quality: crate::settings::QualityLevel,
    pub tint: Color,
}

impl Default for GodRaysEffect {
    fn default() -> Self {
        GodRaysEffect {
            enabled: false,
            intensity: 1.0,
            threshold: 1.0,
            ray_length: 0.8,
            decay: 0.97,
            quality: crate::settings::QualityLevel::Medium,
            tint: Color::WHITE,
        }
    }
}

impl Default for VolumetricFogEffect {
    fn default() -> Self {
        VolumetricFogEffect {
            enabled: false,
            density: 0.03,
            base_height: 0.0,
            height_falloff: 0.15,
            anisotropy: 0.6,
            tint: Color::WHITE,
            sky_light: 0.5,
            local_lights: 1.0,
            max_distance: 80.0,
            quality: crate::settings::QualityLevel::Medium,
        }
    }
}

/// Contrast adaptive sharpening: the final image crisper where it's soft (after upscaling or
/// temporal anti-aliasing), less where it already has contrast, so edges don't ring.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct SharpeningEffect {
    pub enabled: bool,
    /// 0 to 1.
    pub sharpness: f32,
}

impl Default for SharpeningEffect {
    fn default() -> Self {
        SharpeningEffect {
            enabled: false,
            sharpness: 0.5,
        }
    }
}

/// How depth of field decides how blurred each thing is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum DepthOfFieldMode {
    /// Set by hand: a sharp band around the focus, and how far in front and behind it things
    /// take to blur to their most.
    #[default]
    Manual,
    /// As a real lens: its focal length and aperture (f-stop) on a full-frame sensor (24 mm
    /// tall); a longer lens or a wider aperture (a smaller f-number), less in focus.
    Physical,
}

/// Where depth of field takes its focus from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum FocusDistanceMode {
    /// The volume's *Focus Distance*.
    #[default]
    Volume,
    /// The camera's own *Focus Distance*: each camera focused where it is, its focus
    /// animated with it.
    Camera,
}

/// What's nearer or farther than the focus, blurred, as through a camera's lens.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct DepthOfFieldEffect {
    pub enabled: bool,
    pub mode: DepthOfFieldMode,
    /// The distance in focus (meters)…
    pub focus_distance: f32,
    /// …or the camera's (see [`FocusDistanceMode`]).
    pub focus_distance_mode: FocusDistanceMode,
    /// Samples for each pixel's blur: Low 16, Medium 32, High 64 (smoother wide blurs).
    pub quality: crate::settings::QualityLevel,
    /// Manual: the depth around the focus kept sharp (meters)…
    pub focus_range: f32,
    /// …how far in front of it and behind it things take to blur to their most (meters)…
    pub near_transition: f32,
    pub far_transition: f32,
    /// …and how much they blur at most, in front and behind (pixels on a 1080-line screen;
    /// 0: sharp that side).
    pub near_blur: f32,
    pub far_blur: f32,
    /// Physical: the lens's focal length (millimeters; 0: the camera's, from its field of
    /// view on the 24 mm sensor) and its aperture (f-number)…
    pub focal_length: f32,
    pub aperture: f32,
    /// …and the most anything blurs (pixels on a 1080-line screen).
    pub max_blur: f32,
}

impl Default for DepthOfFieldEffect {
    fn default() -> Self {
        DepthOfFieldEffect {
            enabled: false,
            mode: DepthOfFieldMode::Manual,
            focus_distance: 10.0,
            focus_distance_mode: FocusDistanceMode::Volume,
            quality: crate::settings::QualityLevel::Medium,
            focus_range: 3.0,
            near_transition: 5.0,
            far_transition: 10.0,
            near_blur: 8.0,
            far_blur: 8.0,
            focal_length: 50.0,
            aperture: 2.8,
            max_blur: 16.0,
        }
    }
}

/// Things moving fast (or the camera turning) smeared along their motion.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionBlurEffect {
    pub enabled: bool,
    /// The share of a frame's motion smeared (0 to 1).
    pub intensity: f32,
}

impl Default for MotionBlurEffect {
    fn default() -> Self {
        MotionBlurEffect {
            enabled: false,
            intensity: 0.5,
        }
    }
}

/// How HDR light is brought into what a screen shows.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct TonemappingEffect {
    pub enabled: bool,
    pub mode: Tonemapper,
    /// Lookup mode: the table (a `.cube` file, or a strip image of kind Lookup Table) that
    /// takes the image in LogC and gives the screen's colours, and how much of it shows over
    /// Neutral (0 to 1).
    pub lookup: TextureRef,
    pub contribution: f32,
}

impl Default for TonemappingEffect {
    fn default() -> Self {
        TonemappingEffect {
            enabled: false,
            mode: Tonemapper::Neutral,
            lookup: TextureRef::default(),
            contribution: 1.0,
        }
    }
}

/// How bright the image is made.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ExposureEffect {
    pub enabled: bool,
    pub mode: ExposureMode,
    /// Stops: brighter above 0. Automatic exposure adds it to what it measures.
    pub compensation: f32,
    /// Automatic: the exposure's bounds (stops) and how fast it follows (per second).
    pub min_ev: f32,
    pub max_ev: f32,
    pub adaptation_speed: f32,
}

impl Default for ExposureEffect {
    fn default() -> Self {
        ExposureEffect {
            enabled: false,
            mode: ExposureMode::Fixed,
            compensation: 0.0,
            min_ev: -4.0,
            max_ev: 4.0,
            adaptation_speed: 2.0,
        }
    }
}

/// Local exposure: each area of the image exposed on its own, brought towards a mid grey (the
/// shade lifted, the glare tamed), the contrast within each area kept. Its areas are an
/// eighth of the screen's size, told apart by brightness (no halos along bright edges).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalExposureEffect {
    pub enabled: bool,
    /// How far each area goes towards mid grey (0 to 1): at 1, halfway in stops.
    pub strength: f32,
    /// The most an area is brightened or darkened (stops, 0.5 to 4).
    pub limit: f32,
}

impl Default for LocalExposureEffect {
    fn default() -> Self {
        LocalExposureEffect {
            enabled: false,
            strength: 0.5,
            limit: 2.0,
        }
    }
}

/// Bright light glowing into its surroundings.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct BloomEffect {
    pub enabled: bool,
    pub intensity: f32,
    /// Brightness from which things glow (linear, 1 is white).
    pub threshold: f32,
    /// How far the glow spreads (0 to 1).
    pub scatter: f32,
    pub tint: Color,
}

impl Default for BloomEffect {
    fn default() -> Self {
        BloomEffect {
            enabled: false,
            intensity: 0.4,
            threshold: 1.0,
            scatter: 0.7,
            tint: Color::rgb(1.0, 1.0, 1.0),
        }
    }
}

/// White balance, contrast, saturation and tints.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorAdjustments {
    pub enabled: bool,
    /// Warmer above 0, cooler below (-1 to 1); and green to magenta.
    pub temperature: f32,
    pub tint: f32,
    pub contrast: f32,
    pub saturation: f32,
    /// Colours multiplying the dark and the bright parts (white: none).
    pub shadows_tint: Color,
    pub highlights_tint: Color,
}

impl Default for ColorAdjustments {
    fn default() -> Self {
        ColorAdjustments {
            enabled: false,
            temperature: 0.0,
            tint: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            shadows_tint: Color::rgb(1.0, 1.0, 1.0),
            highlights_tint: Color::rgb(1.0, 1.0, 1.0),
        }
    }
}

/// Colour grading beyond the adjustments. On the image in HDR, before tonemapping: a channel
/// mixer. On the tonemapped image (as a screen shows it, 0 to 1): lift, gamma and gain, a hue
/// shift, then curves.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorGradingEffect {
    pub enabled: bool,
    /// What each channel out takes from the red, green and blue in ((1, 0, 0), (0, 1, 0),
    /// (0, 0, 1): as it is).
    pub red_out: Vec3,
    pub green_out: Vec3,
    pub blue_out: Vec3,
    /// Per channel (red, green, blue): lift raises the shadows (0: none), gamma the
    /// midtones (1: none, above 1 brighter), gain multiplies the highlights (1: none).
    pub lift: Vec3,
    pub gamma: Vec3,
    pub gain: Vec3,
    /// Every hue turned round the colour wheel (degrees).
    pub hue_shift: f32,
    /// Curves from what comes in (0 to 1) to what goes out: all channels, then each.
    pub master_curve: crate::curves::Curve,
    pub red_curve: crate::curves::Curve,
    pub green_curve: crate::curves::Curve,
    pub blue_curve: crate::curves::Curve,
    /// Curves along the colour wheel (0 to 1 from red, round by yellow, green, blue and back
    /// to red) and along brightness: a hue shift (0.5: none, 0 and 1 half a turn back and
    /// forward) and saturation (0.5: as it is, 0 grey, 1 twice as saturated).
    pub hue_vs_hue: crate::curves::Curve,
    pub hue_vs_saturation: crate::curves::Curve,
    pub luminance_vs_saturation: crate::curves::Curve,
    /// Last, a lookup table (LUT): a `.cube` file or a strip image of kind Lookup Table,
    /// taking the graded image as a screen shows it; how much of it shows (0 to 1).
    pub lookup: TextureRef,
    pub lookup_contribution: f32,
}

impl Default for ColorGradingEffect {
    fn default() -> Self {
        use crate::curves::Curve;
        ColorGradingEffect {
            enabled: false,
            red_out: Vec3::X,
            green_out: Vec3::Y,
            blue_out: Vec3::Z,
            lift: Vec3::ZERO,
            gamma: Vec3::ONE,
            gain: Vec3::ONE,
            hue_shift: 0.0,
            master_curve: Curve::linear(0.0, 1.0),
            red_curve: Curve::linear(0.0, 1.0),
            green_curve: Curve::linear(0.0, 1.0),
            blue_curve: Curve::linear(0.0, 1.0),
            hue_vs_hue: Curve::linear(0.5, 0.5),
            hue_vs_saturation: Curve::linear(0.5, 0.5),
            luminance_vs_saturation: Curve::linear(0.5, 0.5),
            lookup: TextureRef::default(),
            lookup_contribution: 1.0,
        }
    }
}

impl ColorGradingEffect {
    /// How many points each curve is sampled at for [`ColorGradingEffect::curve_table`].
    pub const CURVE_SAMPLES: usize = 256;

    /// The curves sampled (each at [`Self::CURVE_SAMPLES`] points from 0 to 1), in two rows:
    /// master, red, green and blue; then hue against hue, hue against saturation and
    /// luminance against saturation (and 0). A curve without keys does nothing (as the
    /// identity, or 0.5 for the colour wheel's).
    pub fn curve_table(&self) -> Vec<[f32; 4]> {
        let n = Self::CURVE_SAMPLES;
        let sample = |c: &crate::curves::Curve, none: Option<f32>| -> Vec<f32> {
            let mut sorted = c.clone();
            sorted.keys = c.sorted();
            (0..n)
                .map(|i| {
                    let t = i as f32 / (n - 1) as f32;
                    if sorted.keys.is_empty() {
                        none.unwrap_or(t)
                    } else {
                        sorted.evaluate(t)
                    }
                })
                .collect()
        };
        let rows = [
            [
                sample(&self.master_curve, None),
                sample(&self.red_curve, None),
                sample(&self.green_curve, None),
                sample(&self.blue_curve, None),
            ],
            [
                sample(&self.hue_vs_hue, Some(0.5)),
                sample(&self.hue_vs_saturation, Some(0.5)),
                sample(&self.luminance_vs_saturation, Some(0.5)),
                vec![0.0; n],
            ],
        ];
        rows.iter()
            .flat_map(|r| (0..n).map(move |i| [r[0][i], r[1][i], r[2][i], r[3][i]]))
            .collect()
    }
}

#[cfg(test)]
mod grading_tests {
    use super::*;

    /// A new grading's curves do nothing (straight, the colour wheel's at 0.5); a curve set
    /// shows in its column, and one without keys does nothing too.
    #[test]
    fn colour_grading_curves_sample_into_their_table() {
        let mut g = ColorGradingEffect::default();
        let t = g.curve_table();
        let n = ColorGradingEffect::CURVE_SAMPLES;
        assert_eq!(t.len(), n * 2);
        assert_eq!(t[0], [0.0; 4]);
        assert_eq!(t[n - 1], [1.0; 4]);
        assert!((t[n / 2][0] - (n / 2) as f32 / (n - 1) as f32).abs() < 1e-6);
        assert!(t[n..].iter().all(|v| v[..3] == [0.5, 0.5, 0.5]));
        g.red_curve = crate::curves::Curve::linear(1.0, 0.0);
        g.hue_vs_saturation.keys.clear();
        let t = g.curve_table();
        assert_eq!(t[0][1], 1.0, "red inverted");
        assert_eq!(t[n - 1][1], 0.0);
        assert_eq!(t[n + 7][1], 0.5, "no keys: as it is");
    }
}

/// Darker corners.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct VignetteEffect {
    pub enabled: bool,
    pub intensity: f32,
    pub smoothness: f32,
    pub color: Color,
    /// A circle, whatever the screen's shape; otherwise it follows the screen's shape (an
    /// ellipse on a wide screen), darkening its sides as much as its top and bottom.
    pub rounded: bool,
}

impl Default for VignetteEffect {
    fn default() -> Self {
        VignetteEffect {
            enabled: false,
            intensity: 0.3,
            smoothness: 0.4,
            color: Color::rgb(0.0, 0.0, 0.0),
            rounded: false,
        }
    }
}

/// Colour fringes towards the edges of the image (red out, blue in), as a lens that doesn't
/// focus every colour alike makes them. `intensity` 0 to 1: at 1, about 3 % of the image's
/// width in its corners.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ChromaticAberrationEffect {
    pub enabled: bool,
    pub intensity: f32,
}

impl Default for ChromaticAberrationEffect {
    fn default() -> Self {
        ChromaticAberrationEffect {
            enabled: false,
            intensity: 0.1,
        }
    }
}

/// Ambient occlusion: the shade in creases and where things meet. Its method, quality,
/// strength and reach.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct AmbientOcclusionEffect {
    pub enabled: bool,
    pub mode: crate::settings::AmbientOcclusion,
    pub quality: crate::settings::QualityLevel,
    pub intensity: f32,
    /// Meters.
    pub radius: f32,
    /// CORTAO: smooths its noise with a blur that keeps edges (two cheap passes).
    pub denoise: bool,
    /// Full, or Half: a quarter of the pixels, brought back up by depth (cheaper, softer).
    pub resolution: AoResolution,
}

/// At what resolution ambient occlusion is worked out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum AoResolution {
    /// Every pixel.
    #[default]
    Full,
    /// Half each way: a quarter of the pixels, brought back up by depth.
    Half,
}

impl Default for AmbientOcclusionEffect {
    fn default() -> Self {
        AmbientOcclusionEffect {
            enabled: false,
            mode: crate::settings::AmbientOcclusion::Cortao,
            quality: crate::settings::QualityLevel::Medium,
            intensity: 1.0,
            radius: 0.6,
            denoise: true,
            resolution: AoResolution::Full,
        }
    }
}

/// At what fraction of the resolution screen-space global illumination is traced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum GiResolution {
    /// Every pixel: the sharpest, and four times Half's cost.
    Full,
    /// Half each way: a quarter of the pixels.
    #[default]
    Half,
    /// A ninth of the pixels.
    Third,
    /// A sixteenth of the pixels.
    Quarter,
}

/// Screen-space global illumination: at a fraction of the resolution, a few rays from each
/// pixel find what's around it on screen and bring its light back, smoothed by depth and
/// normal, then added to the lit image. A local bounce on top of the scene's ambient light,
/// lightmaps or probes.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalIlluminationEffect {
    pub enabled: bool,
    /// Its strength (0 to 4).
    pub intensity: f32,
    pub resolution: GiResolution,
    /// Rays a pixel (1 to 8): fewer, cheaper and noisier.
    pub rays: u32,
    /// Depth checks a ray (4 to 32): more find small things farther away.
    pub steps: u32,
    /// How far rays go (meters).
    pub radius: f32,
    /// How far behind what's seen a hit may be (meters): more finds more, and leaks more.
    pub thickness: f32,
    /// The brightest a sample may be: keeps glowing and shiny things from spreading.
    pub radiance_clamp: f32,
    /// Surfaces farther than this from the camera (meters) get none, fading over its last
    /// fifth.
    pub max_distance: f32,
    /// How much light surfaces give back (0 to 1), with the intensity.
    pub diffuse_reflectance: f32,
    /// Each hit narrowed down by two more depth checks: better placed.
    pub refine_hits: bool,
    /// How strictly unlikely hits are dropped (0 none to 1 strict): fewer leaks and patches,
    /// a little valid light lost.
    pub hit_rejection: f32,
    /// The smoothing's spacing (1 to 2): wider is smoother, and loses detail.
    pub spatial_radius: f32,
    /// Accumulated over frames (less noise; the camera's motion reprojects it).
    pub temporal_smoothing: bool,
    /// The history's share each frame (0 to 0.95): more is smoother and slower.
    pub temporal_weight: f32,
    /// The scene's ambient light taken out before the bounce is added (an estimate: a
    /// uniform reflectance; it can take some direct light too).
    pub ambient_override: bool,
    /// How much of the estimated ambient light goes (0 to 1).
    pub ambient_removal: f32,
    /// The reflectance the ambient light is estimated with (0 to 1).
    pub ambient_reflectance: f32,
    /// How much shadows stay over the bounce (0 to 1): at 0 it's added everywhere alike and
    /// can light a shadow up; at 1 it brings a pixel at most to twice what it was, so shadows
    /// keep their darkness and only take its tint (lit surfaces get all of it; each colour
    /// limited apart, a surface gets little of a colour it doesn't show).
    pub keep_shadows: f32,
    /// The bounce light alone, in place of the image.
    pub debug: bool,
}

impl Default for GlobalIlluminationEffect {
    fn default() -> Self {
        GlobalIlluminationEffect {
            enabled: false,
            intensity: 0.6,
            resolution: GiResolution::Half,
            rays: 4,
            steps: 8,
            radius: 3.0,
            thickness: 0.25,
            radiance_clamp: 4.0,
            max_distance: 60.0,
            diffuse_reflectance: 0.5,
            refine_hits: true,
            hit_rejection: 0.75,
            spatial_radius: 1.0,
            temporal_smoothing: false,
            temporal_weight: 0.85,
            ambient_override: false,
            ambient_removal: 0.75,
            ambient_reflectance: 0.5,
            keep_shadows: 0.75,
            debug: false,
        }
    }
}

/// Reflections of the scene (screen-space or traced): their strength, reach, quality and blur.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ReflectionsEffect {
    pub enabled: bool,
    /// Screen Space, or Ray Traced through the scene (when the graphics settings' ray
    /// tracing is on; screen-space otherwise).
    pub tracing: crate::settings::ReflectionTracing,
    pub intensity: f32,
    /// How far reflected rays go (meters).
    pub distance: f32,
    /// Steps along each ray: Low 16, Medium 32, High 64 (fewer gaps in thin things).
    pub quality: crate::settings::QualityLevel,
    /// How thick what's on screen is taken to be (meters): thicker, rays hit more behind
    /// things (and through thin ones less).
    pub thickness: f32,
    /// Surfaces rougher than this (0 to 1) reflect only the sky or probe.
    pub max_roughness: f32,
    /// How much rough surfaces blur what they reflect (0: mirror-sharp, 1: the most), more
    /// the farther the reflected thing is.
    pub blur: f32,
}

impl Default for ReflectionsEffect {
    fn default() -> Self {
        ReflectionsEffect {
            enabled: false,
            tracing: crate::settings::ReflectionTracing::ScreenSpace,
            intensity: 1.0,
            distance: 40.0,
            quality: crate::settings::QualityLevel::Medium,
            thickness: 0.3,
            max_roughness: 0.6,
            blur: 0.5,
        }
    }
}

impl PostProfile {
    /// Switches the effect named by its field (`"bloom"`, `"vignette"`…) on or off.
    pub fn set_effect_enabled(&mut self, field: &str, on: bool) {
        use bevy_reflect::GetPath;
        if let Ok(f) = self.reflect_path_mut(format!("{field}.enabled").as_str()) {
            let _ = f.try_apply(&on);
        }
    }

    /// The effect `field` (`ambient_occlusion`) in this profile, turned on or off (off: a
    /// volume using it turns it off).
    pub fn set_effect(&mut self, field: &str, on: bool) {
        self.set_effect_enabled(field, on);
        self.turned_off.retain(|f| f != field);
        if !on {
            self.turned_off.push(field.to_owned());
        }
    }

    /// The effect `field` out of this profile: neither on nor off (a volume using it leaves
    /// it as it is).
    pub fn remove_effect(&mut self, field: &str) {
        self.set_effect_enabled(field, false);
        self.turned_off.retain(|f| f != field);
    }

    /// Whether the profile has the effect `field`, on or off.
    pub fn has_effect(&self, field: &str) -> bool {
        use bevy_reflect::GetPath;
        let on = self
            .reflect_path(format!("{field}.enabled").as_str())
            .ok()
            .and_then(|f| f.try_downcast_ref::<bool>())
            .copied()
            .unwrap_or(false);
        on || self.turned_off.iter().any(|f| f == field)
    }

    /// This profile with its effects at no strength (no bloom, no vignette, no exposure
    /// change…), the rest as it is: where an effect starts from when a volume blends it in.
    pub fn neutral(&self) -> PostProfile {
        let mut p = self.clone();
        p.exposure.compensation = 0.0;
        p.local_exposure.strength = 0.0;
        p.bloom.intensity = 0.0;
        let c = &mut p.color_adjustments;
        c.temperature = 0.0;
        c.tint = 0.0;
        c.contrast = 0.0;
        c.saturation = 0.0;
        c.shadows_tint = Color::rgb(1.0, 1.0, 1.0);
        c.highlights_tint = Color::rgb(1.0, 1.0, 1.0);
        // Its lookup table faded in from none (the table itself taken from what blends in).
        p.color_grading = ColorGradingEffect {
            enabled: p.color_grading.enabled,
            lookup: p.color_grading.lookup.clone(),
            lookup_contribution: 0.0,
            ..Default::default()
        };
        p.vignette.intensity = 0.0;
        p.chromatic_aberration.intensity = 0.0;
        p.ambient_occlusion.intensity = 0.0;
        p.reflections.intensity = 0.0;
        p.depth_of_field.near_blur = 0.0;
        p.depth_of_field.far_blur = 0.0;
        p.depth_of_field.max_blur = 0.0;
        p.motion_blur.intensity = 0.0;
        p.sharpening.sharpness = 0.0;
        p.god_rays.intensity = 0.0;
        p
    }

    pub fn from_ron(text: &str) -> Result<PostProfile, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum Tonemapper {
    /// Linear, clipped at white.
    None,
    /// Khronos PBR Neutral: keeps colours as they are, rolls off the highlights.
    #[default]
    Neutral,
    /// AgX: filmic, bright colours go towards white as in photographs.
    Agx,
    /// ACES (fitted): contrasty, warm.
    Aces,
    /// A lookup table (LUT) made for it: the image, encoded in LogC (the log curve grading
    /// tools take camera footage in), looked up for the screen's colours. What a grading
    /// tool exports as a "LogC to display" LUT: the tonemapping and the grade in one.
    Lookup,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ExposureMode {
    #[default]
    Fixed,
    /// Measured from the image, as eyes adapt.
    Automatic,
}

/// Captures its surroundings into an image that shiny surfaces inside its box reflect (baked
/// in the editor: *Bake*).
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ReflectionProbe {
    pub enabled: bool,
    /// Baked (in the editor, Lighting > Bake Reflection Probes, or its own Bake button), or
    /// captured while the game runs.
    pub mode: ProbeMode,
    /// A realtime probe's captures: once when it appears, every frame, or when a script
    /// asks (`probe:render()`).
    pub refresh: ProbeRefresh,
    /// The box it covers, centred on the entity: what's inside reflects it.
    pub size: Vec3,
    /// Meters from the box's walls over which it fades in (from the sky, or another probe).
    pub blend_distance: f32,
    /// Reflections bend to the box's walls: right for rooms.
    pub box_projection: bool,
    /// Where two probes overlap, the higher wins.
    pub importance: f32,
    pub intensity: f32,
    /// The layers it captures (bit n: layer n): what's on the others isn't in its reflection
    /// (the player's car in the road's, small props in a room's).
    pub culling_mask: u32,
    /// The baked image (none: a baked probe does nothing until it's baked).
    pub baked: ProbeRef,
    /// A panorama to bake it from instead of the scene (high dynamic range, 2:1, mapped as a
    /// sky's HDRI): surroundings made elsewhere. None: the scene's.
    pub image: TextureRef,
}

/// A flat mirror: the mesh renderer on its entity (a plane, water, a polished floor)
/// reflects the scene as a mirror along its surface would (through the entity, facing its up),
/// drawn again from below it each frame: exact where reflection probes and screen-space
/// reflections can't be (what's off screen, what moves). The nearest one each camera sees.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanarReflection {
    pub enabled: bool,
    /// The share of the camera's resolution it's drawn at (0.25 to 1): lower is cheaper,
    /// blurrier.
    pub resolution: f32,
    pub intensity: f32,
    /// Meters below the surface still reflected (what touches it, without a gap).
    pub clip_offset: f32,
    /// How much softer the reflection gets the higher above the surface what it shows is:
    /// meters of spread for each meter of height (a polished floor: sharp where a tyre
    /// touches it, soft towards the roof). 0: sharp throughout, a mirror.
    pub blur: f32,
}

impl Default for PlanarReflection {
    fn default() -> Self {
        PlanarReflection {
            enabled: true,
            resolution: 0.5,
            intensity: 1.0,
            clip_offset: 0.02,
            blur: 0.0,
        }
    }
}

/// A grid of light probes filling a box (its size, centred on the entity, turned with it):
/// each bakes the light arriving at it from every direction (Lighting > Bake Light Probes),
/// and what's drawn inside the box takes its ambient light from the probes round it instead
/// of the sky's: darker under a roof, tinted by a red wall beside it. For what moves most of
/// all (characters, cars, props), which nothing else lights indirectly.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct LightProbeGroup {
    pub enabled: bool,
    /// Baked in the editor, or traced while the game runs (and in the editor), every frame:
    /// light from what moves and from lights that change, bouncing round the scene.
    pub mode: LightProbeMode,
    pub size: Vec3,
    /// Meters between probes (at most 32 along each side): closer catches more, takes
    /// longer to bake.
    pub spacing: f32,
    pub intensity: f32,
    /// What the bake found: for each probe (x fastest, then y, then z), nine colours (RGB):
    /// the light round it as spherical harmonics, ready to light a surface facing any way.
    pub baked: Vec<f32>,
    /// The grid it was baked for (probes along x, y and z): another box or spacing needs
    /// baking again.
    pub baked_grid: [u32; 3],
}

/// Where a light probe group's light comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum LightProbeMode {
    /// Baked in the editor (Lighting > Bake Light Probes), kept in the scene.
    #[default]
    Baked,
    /// Traced on the GPU every frame against the scene (64 rays a probe), each frame's
    /// light blended with the last's: it follows the sun, lights and what's opaque and not
    /// skinned, a few frames behind.
    Realtime,
}

impl Default for LightProbeGroup {
    fn default() -> Self {
        LightProbeGroup {
            enabled: true,
            mode: LightProbeMode::Baked,
            size: Vec3::new(10.0, 4.0, 10.0),
            spacing: 2.5,
            intensity: 1.0,
            baked: Vec::new(),
            baked_grid: [0; 3],
        }
    }
}

/// Spherical harmonics' numbers a probe keeps: nine colours.
pub const PROBE_SH: usize = 27;

impl LightProbeGroup {
    /// Probes along x, y and z: from one wall of the box to the other, `spacing` apart (2 to
    /// 32).
    pub fn grid(&self) -> [u32; 3] {
        let n =
            |side: f32| ((side.max(0.0) / self.spacing.max(0.05)).ceil() as u32 + 1).clamp(2, 32);
        [n(self.size.x), n(self.size.y), n(self.size.z)]
    }

    /// Where probe `i` (x fastest, then y, then z) is, in the entity's space.
    pub fn probe_position(&self, i: usize) -> Vec3 {
        let [nx, ny, _] = self.grid().map(|n| n as usize);
        let (x, y, z) = (i % nx, (i / nx) % ny, i / (nx * ny));
        let [gx, gy, gz] = self.grid();
        let at = |k: usize, n: u32, side: f32| side * (k as f32 / (n - 1) as f32 - 0.5);
        Vec3::new(
            at(x, gx, self.size.x),
            at(y, gy, self.size.y),
            at(z, gz, self.size.z),
        )
    }

    /// Whether it's baked for the grid it has now.
    pub fn is_baked(&self) -> bool {
        let g = self.grid();
        g == self.baked_grid && self.baked.len() == g.iter().product::<u32>() as usize * PROBE_SH
    }

    /// The light at `local` (in the entity's space) blended from the eight probes round it,
    /// times its intensity; `None` outside the box or before it's baked.
    pub fn sample(&self, local: Vec3) -> Option<[f32; PROBE_SH]> {
        if !self.is_baked() {
            return None;
        }
        self.sample_with(&self.baked, local)
    }

    /// As [`LightProbeGroup::sample`], from `data` (its probes' light, as `baked` keeps it:
    /// a realtime group's latest).
    pub fn sample_with(&self, data: &[f32], local: Vec3) -> Option<[f32; PROBE_SH]> {
        let count = self.grid().iter().product::<u32>() as usize;
        if !self.enabled || data.len() < count * PROBE_SH {
            return None;
        }
        let half = self.size * 0.5;
        if local.abs().cmpgt(half + Vec3::splat(1e-4)).any() {
            return None;
        }
        let g = self.grid();
        let mut cell = [0usize; 3];
        let mut t = [0.0f32; 3];
        for a in 0..3 {
            let n = g[a] as usize;
            let side = self.size[a].max(1e-6);
            let f = ((local[a] + half[a]) / side).clamp(0.0, 1.0) * (n - 1) as f32;
            let c = (f.floor() as usize).min(n - 2);
            cell[a] = c;
            t[a] = f - c as f32;
        }
        let (nx, ny) = (g[0] as usize, g[1] as usize);
        let mut out = [0.0f32; PROBE_SH];
        for corner in 0..8 {
            let d = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
            let w: f32 = (0..3)
                .map(|a| if d[a] == 1 { t[a] } else { 1.0 - t[a] })
                .product();
            if w <= 0.0 {
                continue;
            }
            let i = (cell[0] + d[0]) + (cell[1] + d[1]) * nx + (cell[2] + d[2]) * nx * ny;
            let Some(probe) = data.get(i * PROBE_SH..(i + 1) * PROBE_SH) else {
                continue;
            };
            for (o, v) in out.iter_mut().zip(probe) {
                *o += v * w;
            }
        }
        let k = self.intensity.max(0.0);
        Some(out.map(|v| v * k))
    }
}

/// Where cameras go, for baked occlusion culling (Window > Occlusion Culling): the cells
/// inside its box (its size, centred on the entity) are baked. Without any, the cells round
/// everything static are; cameras outside them see everything.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct OcclusionArea {
    pub size: Vec3,
}

impl Default for OcclusionArea {
    fn default() -> Self {
        OcclusionArea {
            size: Vec3::new(50.0, 10.0, 50.0),
        }
    }
}

/// Where realtime global illumination's probes go: its box (its size, centred on the entity,
/// turned and scaled with it) instead of the whole scene's, so a room in a big world keeps
/// them close. With several, the box round them all; outside it, surfaces are lit as without
/// realtime GI (light probes, the sky).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct RealtimeGiVolume {
    pub enabled: bool,
    pub size: Vec3,
}

impl Default for RealtimeGiVolume {
    fn default() -> Self {
        RealtimeGiVolume {
            enabled: true,
            size: Vec3::new(20.0, 8.0, 20.0),
        }
    }
}

/// Where a reflection probe's image comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ProbeMode {
    #[default]
    Baked,
    Realtime,
}

/// When a realtime probe captures what's around it (six views of the scene and their
/// filtering: costly, every frame).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ProbeRefresh {
    #[default]
    OnStart,
    EveryFrame,
    ViaScripting,
}

/// How many times scripts asked a realtime probe to capture (`probe:render()`), while the
/// game runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProbeRenders(pub u64);

impl Default for ReflectionProbe {
    fn default() -> Self {
        ReflectionProbe {
            enabled: true,
            mode: ProbeMode::Baked,
            refresh: ProbeRefresh::OnStart,
            size: Vec3::splat(10.0),
            blend_distance: 1.0,
            box_projection: false,
            importance: 1.0,
            intensity: 1.0,
            culling_mask: u32::MAX,
            baked: ProbeRef::default(),
            image: TextureRef::default(),
        }
    }
}

/// Levels of detail: the entity's children, in order, are LOD 0, 1, 2…; the one shown is
/// chosen by how much of the screen's height the object takes. Below `cull`, none.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct LodGroup {
    pub enabled: bool,
    /// The screen height (0 to 1) below which LOD 1, 2 and 3 take over (0: unused).
    pub lod1: f32,
    pub lod2: f32,
    pub lod3: f32,
    pub cull: f32,
}

impl Default for LodGroup {
    fn default() -> Self {
        LodGroup {
            enabled: true,
            lod1: 0.5,
            lod2: 0.25,
            lod3: 0.1,
            cull: 0.01,
        }
    }
}

impl LodGroup {
    /// The level to show for an object `height` of the screen tall (None: culled).
    pub fn level(&self, height: f32) -> Option<usize> {
        if height < self.cull {
            return None;
        }
        let mut level = 0;
        for (i, t) in [self.lod1, self.lod2, self.lod3].into_iter().enumerate() {
            if t > 0.0 && height < t {
                level = i + 1;
            }
        }
        Some(level)
    }

    /// How much of the screen's height (0 to 1 and over) an object `size` across takes,
    /// `distance` away from a camera with a vertical field of view of `fov` radians, or
    /// orthographic with `ortho` half its view's height.
    pub fn screen_height(size: f32, distance: f32, fov: f32, ortho: Option<f32>) -> f32 {
        match ortho {
            Some(h) => size / (2.0 * h.max(1e-3)),
            None => size / (2.0 * distance.max(1e-3) * (fov * 0.5).tan().max(1e-3)),
        }
    }
}

/// How a rigid body moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum BodyType {
    /// Moved by physics: gravity, forces, collisions.
    #[default]
    Dynamic,
    /// Moved by its transform (scripts, animation); pushes dynamic bodies, nothing pushes it.
    Kinematic,
    /// Never moves: floors, walls.
    Static,
}

/// Puts the entity under physics. Its colliders (its own and its children's without a body of
/// their own) give it its shape.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct RigidBody {
    pub enabled: bool,
    pub body_type: BodyType,
    /// Kilograms.
    pub mass: f32,
    /// Its centre of mass from its colliders' shapes; off: `center_of_mass`.
    pub auto_center_of_mass: bool,
    /// Where it balances, in its own space (meters): low makes a car hard to roll over.
    pub center_of_mass: Vec3,
    /// How hard it is to turn about each of its axes, from its colliders' shapes; off:
    /// `inertia`.
    pub auto_inertia: bool,
    /// Its rotational inertia about its own X, Y and Z axes through the centre of mass
    /// (kg·m²).
    pub inertia: Vec3,
    /// How quickly it slows down moving and turning, as through air (0: not at all).
    pub linear_damping: f32,
    pub angular_damping: f32,
    /// How much gravity pulls it (1: as everything else, 0: floats).
    pub gravity_scale: f32,
    /// Smooths its motion between physics steps (they run at a fixed rate, frames don't).
    pub interpolate: bool,
    /// Continuous collision detection: fast bodies don't pass through thin ones (costs more).
    pub continuous: bool,
    pub freeze_position_x: bool,
    pub freeze_position_y: bool,
    pub freeze_position_z: bool,
    pub freeze_rotation_x: bool,
    pub freeze_rotation_y: bool,
    pub freeze_rotation_z: bool,
}

impl Default for RigidBody {
    fn default() -> Self {
        RigidBody {
            enabled: true,
            body_type: BodyType::Dynamic,
            mass: 1.0,
            auto_center_of_mass: true,
            center_of_mass: Vec3::ZERO,
            auto_inertia: true,
            inertia: Vec3::ONE,
            linear_damping: 0.0,
            angular_damping: 0.05,
            gravity_scale: 1.0,
            interpolate: true,
            continuous: false,
            freeze_position_x: false,
            freeze_position_y: false,
            freeze_position_z: false,
            freeze_rotation_x: false,
            freeze_rotation_y: false,
            freeze_rotation_z: false,
        }
    }
}

/// A collider's shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
pub enum ColliderShape {
    #[default]
    Box,
    Sphere,
    /// Along Y: a cylinder with half spheres at its ends (characters).
    Capsule,
    /// Along Y.
    Cylinder,
    /// The smallest convex shape around the entity's mesh: cheap, for moving bodies.
    ConvexHull,
    /// The mesh split into convex parts (V-HACD): concave and still able to move.
    ConvexDecomposition,
    /// The mesh's triangles as they are: exact, for things that don't move.
    Mesh,
    /// A simplified shell around the entity's mesh and its children's (a car of many parts):
    /// `parts` convex pieces of at most `faces` faces each that cover it, never inside it.
    /// Less detailed than the mesh, cheap in a game, for moving bodies too.
    Optimized,
}

/// How two colliders' friction or bounciness combine when they touch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum CombineMode {
    #[default]
    Average,
    Minimum,
    Multiply,
    Maximum,
}

/// How a collider touches others (`.uphysmat`): how much it resists sliding and how much it
/// bounces, and how each combines with the other collider's.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsMaterial {
    /// 0 ice, 1 rubber.
    pub friction: f32,
    /// 0 not at all, 1 fully.
    pub bounciness: f32,
    pub friction_combine: CombineMode,
    pub bounce_combine: CombineMode,
}

impl Default for PhysicsMaterial {
    fn default() -> Self {
        PhysicsMaterial {
            friction: 0.6,
            bounciness: 0.0,
            friction_combine: CombineMode::Average,
            bounce_combine: CombineMode::Average,
        }
    }
}

impl PhysicsMaterial {
    pub fn from_ron(text: &str) -> Result<PhysicsMaterial, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }
}

/// A shape physics sees: what bodies collide with, or (a trigger) what reports overlaps.
/// Its physics material says how it touches others.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Collider {
    pub enabled: bool,
    pub shape: ColliderShape,
    /// Sizes the box, sphere, capsule or cylinder to the entity's mesh.
    pub fit_to_mesh: bool,
    /// Its centre, from the entity's.
    pub center: Vec3,
    /// Box: its size.
    pub size: Vec3,
    /// Sphere, capsule and cylinder.
    pub radius: f32,
    /// Capsule (ends included) and cylinder.
    pub height: f32,
    /// Optimized: how many convex pieces it's made of (1 to 16). One wraps it all (a car);
    /// more follow its hollows (an arch, a building's courtyard).
    pub parts: u32,
    /// Optimized: the most faces each piece has (8 to 128). More fit it closer.
    pub faces: u32,
    /// Optimized: the layers whose meshes it wraps, among its children's (its own entity's
    /// always): leave a car's wheels out by putting them on a layer of their own.
    pub mesh_layers: u32,
    /// Reports what enters and leaves it (on_trigger_enter, on_trigger_exit) instead of
    /// colliding.
    pub is_trigger: bool,
    /// Its physics material (`.uphysmat`); empty: the physics settings' default one.
    pub material: PhysicsMaterialRef,
}

impl Default for Collider {
    fn default() -> Self {
        Collider {
            enabled: true,
            shape: ColliderShape::Box,
            fit_to_mesh: true,
            center: Vec3::ZERO,
            size: Vec3::ONE,
            radius: 0.5,
            height: 2.0,
            parts: 1,
            faces: 32,
            mesh_layers: u32::MAX,
            is_trigger: false,
            material: PhysicsMaterialRef::default(),
        }
    }
}

impl Collider {
    /// The collider a built-in mesh comes with (`"builtin:cube"`…) when it's made in the
    /// editor: its own shape, fitted to it; a plane gets a slab under it, so what lands on it
    /// doesn't go through a sheet of no thickness.
    pub fn for_builtin(mesh: &str) -> Option<Collider> {
        let shape = match mesh.strip_prefix("builtin:")? {
            "cube" => ColliderShape::Box,
            "sphere" => ColliderShape::Sphere,
            "capsule" => ColliderShape::Capsule,
            "cylinder" => ColliderShape::Cylinder,
            "plane" => {
                return Some(Collider {
                    fit_to_mesh: false,
                    // As thin as the plane, on it.
                    size: Vec3::new(10.0, 0.01, 10.0),
                    center: Vec3::ZERO,
                    ..Default::default()
                });
            }
            _ => return None,
        };
        Some(Collider {
            shape,
            ..Default::default()
        })
    }
}

/// Walks the entity over the world without physics pushing it: scripts move it
/// (`self.character:move`), it slides along walls, climbs steps and slopes up to a limit and
/// stays on the ground. Its shape is a capsule.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct CharacterController {
    pub enabled: bool,
    /// The capsule: its height (ends included), radius and centre from the entity's.
    pub height: f32,
    pub radius: f32,
    pub center: Vec3,
    /// The highest step it walks up (meters).
    pub step_offset: f32,
    /// The steepest slope it climbs (degrees).
    pub slope_limit: f32,
    /// A thin gap kept from what it touches, against getting stuck.
    pub skin_width: f32,
    /// Keeps it on the ground going down slopes and steps this high.
    pub snap_to_ground: f32,
}

impl Default for CharacterController {
    fn default() -> Self {
        CharacterController {
            enabled: true,
            height: 2.0,
            radius: 0.5,
            center: Vec3::new(0.0, 1.0, 0.0),
            step_offset: 0.3,
            slope_limit: 45.0,
            skin_width: 0.02,
            snap_to_ground: 0.2,
        }
    }
}

/// What a joint lets the bodies do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum JointKind {
    /// Held together as one.
    #[default]
    Fixed,
    /// Turns around an axis: doors, wheels.
    Hinge,
    /// Turns any way around a point: ragdoll shoulders, chains.
    Ball,
    /// Slides along an axis: drawers, pistons.
    Slider,
    /// Pulled towards a distance as by a spring.
    Spring,
}

/// What a hinge's or slider's motor does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum JointMotor {
    /// No motor: it moves as it's pushed.
    #[default]
    Off,
    /// Turns (or slides) at `motor_speed`.
    Speed,
    /// Turns (or slides) to `motor_target`, at `motor_speed` at most, and holds there.
    Position,
}

/// Ties the entity's rigid body to another's (`connected`), or to the world when empty.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Joint {
    pub enabled: bool,
    pub kind: JointKind,
    /// The other body's entity (none: the world).
    pub connected: EntityId,
    /// Where the joint is, on this body and on the other (from each entity).
    pub anchor: Vec3,
    pub connected_anchor: Vec3,
    /// Hinge and slider: the axis (on this body).
    pub axis: Vec3,
    /// Hinge (degrees) and slider (meters): how far it may go each way.
    pub use_limits: bool,
    pub min_limit: f32,
    pub max_limit: f32,
    /// Spring: its length at rest, its stiffness and damping.
    pub rest_length: f32,
    pub stiffness: f32,
    pub damping: f32,
    /// The two bodies still collide with each other.
    pub collide_connected: bool,
    /// Hinge and slider: a motor. Its speed in degrees (hinge) or meters (slider) a second,
    /// its target in degrees or meters from where the joint was made, and the most it pushes
    /// with: newton-meters for a hinge, newtons for a slider.
    pub motor: JointMotor,
    pub motor_speed: f32,
    pub motor_target: f32,
    pub motor_force: f32,
    /// It breaks (switches off, and the entity's scripts hear `on_joint_break`) when it holds
    /// the bodies with more than this force (newtons) or torque (newton-meters); 0: never.
    pub break_force: f32,
    pub break_torque: f32,
}

impl Default for Joint {
    fn default() -> Self {
        Joint {
            enabled: true,
            kind: JointKind::Fixed,
            connected: EntityId(0),
            anchor: Vec3::ZERO,
            connected_anchor: Vec3::ZERO,
            axis: Vec3::X,
            use_limits: false,
            min_limit: -45.0,
            max_limit: 45.0,
            rest_length: 1.0,
            stiffness: 50.0,
            damping: 2.0,
            collide_connected: false,
            motor: JointMotor::Off,
            motor_speed: 90.0,
            motor_target: 0.0,
            motor_force: 100.0,
            break_force: 0.0,
            break_torque: 0.0,
        }
    }
}

/// Draws a mesh at the entity's transform with a material (the default one if none), tinted
/// by `color` (white, the default: the material as it is); `texture`, if set, replaces the
/// material's base map.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct MeshRenderer {
    pub enabled: bool,
    pub mesh: MeshRef,
    pub material: MaterialRef,
    pub color: Color,
    pub texture: TextureRef,
    pub cast_shadows: bool,
    pub receive_shadows: bool,
    /// Decals land on it (off: on characters, moving things, what decals shouldn't mark).
    pub receive_decals: bool,
    /// With Light Layers on in the graphics settings: the light layers it's on (a bit each,
    /// of 8), lit only by the lights on one of them.
    pub light_layers: u8,
    /// Where its light probes and reflection probes are read: at this entity's position
    /// (none, the default: at the centre of its bounds). For a part of something big that
    /// should be lit as one, or something lit as if it stood elsewhere.
    pub probe_anchor: EntityId,
}

impl Default for MeshRenderer {
    fn default() -> Self {
        MeshRenderer {
            enabled: true,
            mesh: MeshRef::new("builtin:cube"),
            material: MaterialRef::default(),
            color: Color::WHITE,
            texture: TextureRef::default(),
            cast_shadows: true,
            receive_shadows: true,
            receive_decals: true,
            light_layers: 1,
            probe_anchor: EntityId(0),
        }
    }
}

impl MeshRenderer {
    /// The light grey built-in shapes are made in (so they aren't glaring white).
    pub const SHAPE_GREY: Color = Color::rgb(0.82, 0.82, 0.82);

    /// A renderer of `mesh`: a built-in shape (`builtin:…`) light grey, anything else (a
    /// model's mesh) white, its material's colours as they are.
    pub fn with_mesh(mesh: &str) -> Self {
        MeshRenderer {
            mesh: MeshRef::new(mesh),
            color: if mesh.starts_with("builtin:") {
                Self::SHAPE_GREY
            } else {
                Color::WHITE
            },
            ..Default::default()
        }
    }
}

/// A value a script exposes to the inspector.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[reflect(no_field_bounds)]
pub enum ScriptValue {
    Number(f64),
    Bool(bool),
    Text(String),
    Vector(Vec3),
    Color(Color),
    /// An entity of the scene, if one is set.
    Entity(Option<EntityId>),
    /// An asset (a prefab, a texture…) by GUID; empty when none is set.
    Asset(String),
    List(Vec<ScriptValue>),
    Curve(crate::curves::Curve),
    Gradient(crate::curves::Gradient),
}

impl ScriptValue {
    /// Calls `f` on every entity reference inside (lists included).
    pub fn entities_mut(&mut self, f: &mut impl FnMut(&mut EntityId)) {
        match self {
            ScriptValue::Entity(Some(id)) => f(id),
            ScriptValue::List(items) => {
                for i in items {
                    i.entities_mut(f);
                }
            }
            _ => {}
        }
    }

    /// Calls `f` on every asset GUID inside (lists included).
    pub fn assets(&self, f: &mut impl FnMut(&str)) {
        match self {
            ScriptValue::Asset(g) if !g.is_empty() => f(g),
            ScriptValue::List(items) => {
                for i in items {
                    i.assets(f);
                }
            }
            _ => {}
        }
    }
}

/// A field of a script set in the inspector, overriding the script's own value.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
pub struct ScriptField {
    pub name: String,
    pub value: ScriptValue,
}

/// One script on an entity, and the fields set for it.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptSlot {
    pub enabled: bool,
    pub script: ScriptRef,
    pub fields: Vec<ScriptField>,
}

impl Default for ScriptSlot {
    fn default() -> Self {
        ScriptSlot {
            enabled: true,
            script: ScriptRef::default(),
            fields: Vec::new(),
        }
    }
}

impl ScriptSlot {
    pub fn new(script: ScriptRef) -> Self {
        ScriptSlot {
            script,
            ..Default::default()
        }
    }

    pub fn field(&self, name: &str) -> Option<&ScriptValue> {
        self.fields
            .iter()
            .find(|f| f.name == name)
            .map(|f| &f.value)
    }

    pub fn set_field(&mut self, name: &str, value: ScriptValue) {
        match self.fields.iter_mut().find(|f| f.name == name) {
            Some(f) => f.value = value,
            None => self.fields.push(ScriptField {
                name: name.to_owned(),
                value,
            }),
        }
    }
}

/// The Luau scripts on an entity, run in order while the game plays.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Scripts {
    pub slots: Vec<ScriptSlot>,
}

/// Whether field `field` of `value` (a component, a profile's effect, settings) means
/// anything with the values the rest of it has: an orthographic camera's field of view, a
/// directional light's range, a global volume's shape don't. The Inspector hides those.
pub fn field_applies(value: &dyn bevy_reflect::PartialReflect, field: &str) -> bool {
    use crate::settings::{
        AmbientMode, AmbientOcclusion, FogMode, GraphicsSettings, Lighting, ShadowFiltering,
        ShadowQuality, SkyMode, Upscaler,
    };
    // Global illumination's: the history's weight while smoothing, the ambient's while
    // overriding it.
    if let Some(g) = value.try_downcast_ref::<GlobalIlluminationEffect>() {
        return match field {
            "temporal_weight" => g.temporal_smoothing,
            "ambient_removal" | "ambient_reflectance" => g.ambient_override,
            _ => true,
        };
    }
    // UI effects: each one's settings while it's on.
    if let Some(fx) = value.try_downcast_ref::<UiEffects>() {
        let on = |prefix: &str| match prefix {
            "shadow" => fx.shadow,
            "outline" => fx.outline,
            "glow" => fx.glow,
            "inner_shadow" => fx.inner_shadow,
            "gradient" => fx.gradient,
            _ => true,
        };
        return match field {
            "shadow_color" | "shadow_offset" | "shadow_softness" | "shadow_spread" => on("shadow"),
            "outline_color" | "outline_width" | "outline_position" => on("outline"),
            "glow_color" | "glow_size" => on("glow"),
            "inner_shadow_color" | "inner_shadow_size" => on("inner_shadow"),
            "gradient_colors" | "gradient_kind" => on("gradient"),
            "gradient_angle" => fx.gradient && fx.gradient_kind == GradientKind::Linear,
            "blur_radius" | "backdrop_saturation" | "tint_color" => {
                fx.background_blur != BackgroundBlur::None
            }
            "refraction" | "rim_width" | "dispersion" | "highlight" | "light_angle" => {
                fx.background_blur == BackgroundBlur::Glass
            }
            _ => true,
        };
    }
    if let Some(t) = value.try_downcast_ref::<Text3D>() {
        return match field {
            "outline_color" | "outline_width" => t.outline,
            _ => true,
        };
    }
    // UI text: its sizes while auto-sized.
    if let Some(t) = value.try_downcast_ref::<UiText>() {
        return match field {
            "min_size" | "max_size" => t.auto_size,
            "font_size" => !t.auto_size,
            "style" => !t.style_sheet.is_none(),
            _ => true,
        };
    }
    // A UI image's settings for its type.
    if let Some(i) = value.try_downcast_ref::<UiImage>() {
        let t = i.image_type;
        return match field {
            "preserve_aspect" => matches!(t, UiImageType::Simple | UiImageType::Filled),
            "border_left" | "border_right" | "border_top" | "border_bottom" | "fill_center" => {
                t == UiImageType::Sliced
            }
            "pixel_scale" => matches!(t, UiImageType::Sliced | UiImageType::Tiled),
            "fill_method" | "fill_origin" | "fill_amount" => t == UiImageType::Filled,
            "fill_clockwise" => t == UiImageType::Filled && i.fill_method == UiFillMethod::Radial,
            _ => true,
        };
    }
    if let Some(w) = value.try_downcast_ref::<crate::wheel::WheelCollider>() {
        let mf = w.tyre_model == crate::wheel::TyreModel::MagicFormula;
        return match field {
            "forward_grip" | "side_grip" | "forward_slip_peak" | "side_slip_peak"
            | "slide_grip" => !mf,
            "longitudinal" | "lateral" | "load_sensitivity" | "nominal_load"
            | "relaxation_length" => mf,
            _ => true,
        };
    }
    if let Some(l) = value.try_downcast_ref::<Lighting>() {
        let fog = |mode: bool| l.fog && mode;
        return match field {
            "sky_tint" => l.sky == SkyMode::Procedural,
            "ground_color" | "atmosphere" | "sun_size" => {
                matches!(l.sky, SkyMode::Procedural | SkyMode::Physical)
            }
            "haze" | "clouds" => l.sky == SkyMode::Physical,
            "cloud_coverage"
            | "cloud_density"
            | "cloud_height"
            | "cloud_thickness"
            | "cloud_wind_speed"
            | "cloud_wind_direction"
            | "cloud_shadows" => l.sky == SkyMode::Physical && l.clouds,
            // The ambient light can come from the gradient whatever the sky is.
            "gradient_top" | "gradient_horizon" | "gradient_bottom" => {
                l.sky == SkyMode::Gradient || l.ambient == AmbientMode::Gradient
            }
            "hdri" | "hdri_rotation" | "hdri_exposure" => l.sky == SkyMode::Hdri,
            "sky_color" => l.sky == SkyMode::Color,
            "ambient_color" => l.ambient == AmbientMode::Color,
            "fog_mode" | "fog_color" => l.fog,
            "fog_density" => fog(l.fog_mode != FogMode::Linear),
            "fog_start" | "fog_end" => fog(l.fog_mode == FogMode::Linear),
            _ => true,
        };
    }
    // What the bake keeps: not edited by hand.
    if value.try_downcast_ref::<LightProbeGroup>().is_some() {
        return !matches!(field, "baked" | "baked_grid");
    }
    // Realtime global illumination's settings: while it's on.
    if let Some(g) = value.try_downcast_ref::<crate::settings::RealtimeGiSettings>() {
        return field == "enabled" || g.enabled;
    }
    if let Some(c) = value.try_downcast_ref::<Camera>() {
        return match field {
            "field_of_view" => c.projection == Projection::Perspective,
            "orthographic_size" => c.projection == Projection::Orthographic,
            "background" => c.clear_flags == ClearFlags::SolidColor,
            "volume_mask" => c.post_processing,
            "taa_history" | "taa_clip" => c.anti_aliasing == crate::settings::AntiAliasing::Taa,
            _ => true,
        };
    }
    if let Some(l) = value.try_downcast_ref::<Light>() {
        return match field {
            "range" => l.kind != LightKind::Directional,
            "spot_angle" => matches!(l.kind, LightKind::Spot | LightKind::Pyramid),
            "inner_spot_angle" => l.kind == LightKind::Spot,
            "shadow_strength" | "shadow_bias" | "shadow_normal_bias" => {
                l.shadows != ShadowType::None
            }
            // An area light's shadows are as soft as its own size.
            "light_size" => {
                l.shadows == ShadowType::Pcss && !l.kind.is_area() && l.kind != LightKind::Box
            }
            "area_size" => {
                l.kind.is_area() || matches!(l.kind, LightKind::Pyramid | LightKind::Box)
            }
            "cookie" => !matches!(l.kind, LightKind::Point | LightKind::Tube),
            "cookie_size" => l.kind == LightKind::Directional,
            _ => true,
        };
    }
    if let Some(d) = value.try_downcast_ref::<DepthOfFieldEffect>() {
        let manual = d.mode == DepthOfFieldMode::Manual;
        return match field {
            "focus_range" | "near_transition" | "far_transition" | "near_blur" | "far_blur" => {
                manual
            }
            "focal_length" | "aperture" | "max_blur" => !manual,
            _ => true,
        };
    }
    if let Some(c) = value.try_downcast_ref::<Canvas>() {
        let screen = c.render_mode == CanvasMode::Screen;
        let with_screen = c.scale_mode == CanvasScale::ScaleWithScreenSize;
        return match field {
            "scale_mode" => screen,
            "match_width_or_height" => screen && with_screen,
            "scale_factor" => screen && !with_screen,
            "reference_width" | "reference_height" => !screen || with_screen,
            "pixels_per_unit" => !screen,
            _ => true,
        };
    }
    if let Some(v) = value.try_downcast_ref::<Volume>() {
        let local = v.mode == VolumeMode::Local;
        return match field {
            "shape" | "blend_distance" => local,
            "size" => local && v.shape == VolumeShape::Box,
            "radius" => local && v.shape == VolumeShape::Sphere,
            _ => true,
        };
    }
    if let Some(c) = value.try_downcast_ref::<Collider>() {
        use ColliderShape as S;
        let primitive = matches!(c.shape, S::Box | S::Sphere | S::Capsule | S::Cylinder);
        let sized = primitive && !c.fit_to_mesh;
        return match field {
            "fit_to_mesh" => primitive,
            "size" => sized && c.shape == S::Box,
            "radius" => sized && c.shape != S::Box,
            "height" => sized && matches!(c.shape, S::Capsule | S::Cylinder),
            "parts" | "faces" | "mesh_layers" => c.shape == S::Optimized,
            _ => true,
        };
    }
    if let Some(rb) = value.try_downcast_ref::<RigidBody>() {
        let dynamic = rb.body_type == BodyType::Dynamic;
        return match field {
            "interpolate" => rb.body_type != BodyType::Static,
            "body_type" | "enabled" => true,
            "center_of_mass" => dynamic && !rb.auto_center_of_mass,
            "inertia" => dynamic && !rb.auto_inertia,
            _ => dynamic,
        };
    }
    if let Some(j) = value.try_downcast_ref::<Joint>() {
        let axis = matches!(j.kind, JointKind::Hinge | JointKind::Slider);
        return match field {
            "axis" | "use_limits" | "motor" => axis,
            "min_limit" | "max_limit" => axis && j.use_limits,
            "motor_speed" | "motor_force" => axis && j.motor != JointMotor::Off,
            "motor_target" => axis && j.motor == JointMotor::Position,
            "rest_length" | "stiffness" | "damping" => j.kind == JointKind::Spring,
            _ => true,
        };
    }
    if let Some(a) = value.try_downcast_ref::<AudioSource>() {
        return match field {
            "min_distance" | "max_distance" | "occlusion" | "reverb_send" => a.spatial,
            "occlusion_strength" => a.spatial && a.occlusion,
            _ => true,
        };
    }
    // Reflections: the screen's steps, thickness and blur only while marching through it
    // (traced ones spread as rough as the surface is).
    if let Some(r) = value.try_downcast_ref::<ReflectionsEffect>() {
        return match field {
            "quality" | "thickness" | "blur" => {
                r.tracing == crate::settings::ReflectionTracing::ScreenSpace
            }
            _ => true,
        };
    }
    if let Some(z) = value.try_downcast_ref::<ReverbZone>() {
        return match field {
            "room_size" | "damping" => z.preset == ReverbPreset::Custom,
            "size" => z.shape == VolumeShape::Box,
            "radius" => z.shape == VolumeShape::Sphere,
            _ => true,
        };
    }
    if let Some(w) = value.try_downcast_ref::<WindZone>() {
        return field != "radius" || w.mode == WindZoneMode::Spherical;
    }
    if let Some(e) = value.try_downcast_ref::<ExposureEffect>() {
        return match field {
            "min_ev" | "max_ev" | "adaptation_speed" => e.mode == ExposureMode::Automatic,
            _ => true,
        };
    }
    if let Some(r) = value.try_downcast_ref::<ReflectionsEffect>() {
        // Steps, thickness and blur are the screen's march's: traced rays have none.
        return match field {
            "quality" | "thickness" | "blur" => {
                r.tracing == crate::settings::ReflectionTracing::ScreenSpace
            }
            _ => true,
        };
    }
    if let Some(a) = value.try_downcast_ref::<AmbientOcclusionEffect>() {
        return match field {
            "quality" | "intensity" | "radius" => a.mode != AmbientOcclusion::Off,
            "denoise" => a.mode == AmbientOcclusion::Cortao,
            _ => true,
        };
    }
    if let Some(g) = value.try_downcast_ref::<GraphicsSettings>() {
        return match field {
            "dittosr_sharpness" => g.upscaler == Upscaler::DittoSr,
            "shadow_distance" | "shadow_cascades" | "shadow_filtering" => {
                g.shadows != ShadowQuality::Off
            }
            "cascade_split" => g.shadows != ShadowQuality::Off && g.cascades() > 1,
            "shadow_softness" => {
                g.shadows != ShadowQuality::Off && g.shadow_filtering != ShadowFiltering::Hard
            }
            "light_layer_names" => g.light_layers,
            _ => true,
        };
    }
    true
}

#[cfg(test)]
mod field_tests {
    use super::*;

    #[test]
    fn fields_that_mean_nothing_are_left_out() {
        let mut cam = Camera::default();
        assert!(field_applies(&cam, "field_of_view"));
        assert!(!field_applies(&cam, "orthographic_size"));
        cam.projection = Projection::Orthographic;
        assert!(!field_applies(&cam, "field_of_view"));
        assert!(field_applies(&cam, "orthographic_size"));
        assert!(!field_applies(&cam, "background"), "the sky clears it");
        assert!(!field_applies(&cam, "taa_history"), "SMAA");
        cam.anti_aliasing = crate::settings::AntiAliasing::Taa;
        assert!(field_applies(&cam, "taa_history") && field_applies(&cam, "taa_clip"));

        let mut light = Light::default();
        assert!(!field_applies(&light, "range"), "directional");
        assert!(!field_applies(&light, "light_size"), "soft shadows");
        light.kind = LightKind::Spot;
        light.shadows = ShadowType::Pcss;
        assert!(field_applies(&light, "inner_spot_angle") && field_applies(&light, "light_size"));

        let mut v = Volume::default();
        assert!(!field_applies(&v, "shape") && !field_applies(&v, "size"));
        v.mode = VolumeMode::Local;
        assert!(field_applies(&v, "size") && !field_applies(&v, "radius"));

        let mut c = Collider::default();
        assert!(!field_applies(&c, "size"), "fitted to the mesh");
        c.fit_to_mesh = false;
        assert!(field_applies(&c, "size") && !field_applies(&c, "height"));
        c.shape = ColliderShape::Mesh;
        assert!(!field_applies(&c, "fit_to_mesh") && !field_applies(&c, "radius"));
        assert!(field_applies(&c, "material") && field_applies(&c, "is_trigger"));
        assert!(!field_applies(&c, "parts") && !field_applies(&c, "faces"));
        c.shape = ColliderShape::Optimized;
        assert!(field_applies(&c, "parts") && field_applies(&c, "faces"));
        assert!(!field_applies(&c, "fit_to_mesh") && !field_applies(&c, "size"));

        let mut g = crate::settings::GraphicsSettings::default();
        assert!(field_applies(&g, "cascade_split") && field_applies(&g, "shadow_softness"));
        g.shadow_cascades = 1;
        assert!(
            !field_applies(&g, "cascade_split"),
            "one cascade: nothing to split"
        );
        g.shadow_filtering = crate::settings::ShadowFiltering::Hard;
        assert!(
            !field_applies(&g, "shadow_softness"),
            "hard shadows have no softness"
        );
        g.shadows = crate::settings::ShadowQuality::Off;
        assert!(!field_applies(&g, "shadow_cascades") && !field_applies(&g, "shadow_filtering"));

        let rb = RigidBody {
            body_type: BodyType::Static,
            ..Default::default()
        };
        assert!(!field_applies(&rb, "mass") && !field_applies(&rb, "interpolate"));
        assert!(field_applies(&rb, "body_type"));
        // Its own centre of mass and inertia only when not worked out from its colliders.
        let mut rb = RigidBody::default();
        assert!(!field_applies(&rb, "center_of_mass") && !field_applies(&rb, "inertia"));
        rb.auto_center_of_mass = false;
        rb.auto_inertia = false;
        assert!(field_applies(&rb, "center_of_mass") && field_applies(&rb, "inertia"));

        let mut j = Joint::default();
        assert!(!field_applies(&j, "axis") && !field_applies(&j, "stiffness"));
        assert!(!field_applies(&j, "motor") && field_applies(&j, "break_force"));
        j.kind = JointKind::Hinge;
        assert!(field_applies(&j, "motor") && !field_applies(&j, "motor_speed"));
        j.motor = JointMotor::Speed;
        assert!(field_applies(&j, "motor_force") && !field_applies(&j, "motor_target"));
        j.motor = JointMotor::Position;
        assert!(field_applies(&j, "motor_target"));

        let mut r = ReflectionsEffect::default();
        assert!(field_applies(&r, "quality") && field_applies(&r, "blur"));
        r.tracing = crate::settings::ReflectionTracing::RayTraced;
        assert!(!field_applies(&r, "quality") && !field_applies(&r, "thickness"));
        assert!(!field_applies(&r, "blur"));
        assert!(field_applies(&r, "tracing") && field_applies(&r, "max_roughness"));

        // Anything else shows every field.
        assert!(field_applies(&MeshRenderer::default(), "color"));
        // The physical sky: its own settings, the clouds' only with clouds on.
        use crate::settings::{Lighting, SkyMode};
        let mut l = Lighting {
            sky: SkyMode::Physical,
            ..Default::default()
        };
        assert!(field_applies(&l, "haze") && field_applies(&l, "ground_color"));
        assert!(!field_applies(&l, "sky_tint"));
        assert!(!field_applies(&l, "cloud_coverage"));
        l.clouds = true;
        assert!(field_applies(&l, "cloud_coverage") && field_applies(&l, "cloud_shadows"));
        l.sky = SkyMode::Procedural;
        assert!(!field_applies(&l, "clouds") && !field_applies(&l, "cloud_coverage"));
        assert!(field_applies(&l, "sky_tint"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Built-in shapes come light grey; a model's mesh, and a renderer added as it is, white
    /// (so a model's materials show their own colours).
    #[test]
    fn shapes_are_grey_and_models_white() {
        assert_eq!(MeshRenderer::default().color, Color::WHITE);
        assert_eq!(
            MeshRenderer::with_mesh("builtin:cube").color,
            MeshRenderer::SHAPE_GREY
        );
        assert_eq!(
            MeshRenderer::with_mesh("0123456789abcdef0123456789abcdef#m0").color,
            Color::WHITE
        );
    }

    /// How much of the screen an object takes: a 2 m object 1 m away through a 90° view fills
    /// it; twice as far, half; orthographic, by the view's height alone.
    #[test]
    fn lod_groups_measure_the_screen_an_object_takes() {
        let fov = std::f32::consts::FRAC_PI_2;
        assert!((LodGroup::screen_height(2.0, 1.0, fov, None) - 1.0).abs() < 1e-5);
        assert!((LodGroup::screen_height(2.0, 2.0, fov, None) - 0.5).abs() < 1e-5);
        assert!((LodGroup::screen_height(2.0, 50.0, fov, Some(4.0)) - 0.25).abs() < 1e-5);
        let l = LodGroup::default();
        assert_eq!(
            l.level(LodGroup::screen_height(2.0, 3.0, fov, None)),
            Some(1)
        );
    }

    /// A light probe group's grid spans its box; a point between probes blends the eight
    /// round it (a probe's own place gives its light), nothing outside or before it's baked.
    #[test]
    fn light_probe_groups_blend_the_probes_round_a_point() {
        let mut g = LightProbeGroup {
            size: Vec3::new(4.0, 2.0, 4.0),
            spacing: 2.0,
            ..Default::default()
        };
        assert_eq!(g.grid(), [3, 2, 3]);
        assert_eq!(g.probe_position(0), Vec3::new(-2.0, -1.0, -2.0));
        assert_eq!(g.probe_position(17), Vec3::new(2.0, 1.0, 2.0));
        assert_eq!(g.sample(Vec3::ZERO), None, "not baked");
        // Each probe's first number: its x.
        let n = 18;
        g.baked = (0..n * PROBE_SH)
            .map(|k| {
                if k % PROBE_SH == 0 {
                    g.probe_position(k / PROBE_SH).x
                } else {
                    0.5
                }
            })
            .collect();
        g.baked_grid = g.grid();
        assert!(g.is_baked());
        let at = |g: &LightProbeGroup, p: Vec3, want: f32, k: usize| {
            g.sample(p).is_some_and(|s| (s[k] - want).abs() < 1e-5)
        };
        assert!(at(&g, Vec3::new(2.0, 1.0, 2.0), 2.0, 0));
        assert!(at(&g, Vec3::new(-1.0, 0.3, 0.7), -1.0, 0));
        assert!(at(&g, Vec3::new(0.5, -0.2, -1.5), 0.5, 0));
        assert_eq!(g.sample(Vec3::new(0.0, 0.0, 2.1)), None, "outside");
        g.intensity = 2.0;
        assert!(at(&g, Vec3::ZERO, 1.0, 1));
        // Another spacing: baked for another grid.
        g.spacing = 1.0;
        assert!(!g.is_baked() && g.sample(Vec3::ZERO).is_none());
    }

    /// A new profile has exposure and reflections off (and sharpening); effects are switched
    /// by their field's name; at no strength, sharpening is none.
    #[test]
    fn profiles_start_with_few_effects_and_switch_them_by_name() {
        let mut p = PostProfile::default();
        assert!(!p.exposure.enabled && !p.reflections.enabled && !p.sharpening.enabled);
        p.set_effect_enabled("sharpening", true);
        p.set_effect_enabled("vignette", true);
        p.set_effect_enabled("chromatic_aberration", true);
        p.set_effect_enabled("nothing", true);
        assert!(p.sharpening.enabled && p.vignette.enabled && p.chromatic_aberration.enabled);
        assert_eq!(p.neutral().sharpening.sharpness, 0.0);
        assert_eq!(p.neutral().chromatic_aberration.intensity, 0.0);
        assert!(!p.local_exposure.enabled);
        p.set_effect_enabled("local_exposure", true);
        assert!(p.local_exposure.enabled && p.neutral().local_exposure.strength == 0.0);
        assert_eq!(PostProfile::from_ron(&p.to_ron()).ok(), Some(p));
    }

    #[test]
    fn looking_at_turns_forward_to_the_target() {
        let t = Transform::from_position(Vec3::new(0.0, 0.0, 5.0)).looking_at(Vec3::ZERO);
        let forward = t.rotation * Vec3::NEG_Z;
        assert!(forward.abs_diff_eq(Vec3::NEG_Z, 1e-5));

        let t = Transform::from_position(Vec3::new(3.0, 4.0, 0.0)).looking_at(Vec3::ZERO);
        let forward = t.rotation * Vec3::NEG_Z;
        assert!(forward.abs_diff_eq(Vec3::new(-0.6, -0.8, 0.0), 1e-5));
    }

    #[test]
    fn components_saved_before_enabled_existed_load_enabled() {
        let c: Result<Camera, _> = ron::from_str("(field_of_view: 50.0)");
        assert!(c.is_ok_and(|c| c.enabled && c.field_of_view == 50.0));
        let s: Result<ScriptSlot, _> = ron::from_str("(script: \"abc\")");
        assert!(s.is_ok_and(|s| s.enabled));
    }

    /// An interface colour written without its opacity (as colours were) reads opaque.
    #[test]
    fn interface_colours_without_opacity_are_opaque() {
        let i: Result<UiImage, _> = ron::from_str("(color: (r: 0.5, g: 0.25, b: 1.0))");
        assert!(i.is_ok_and(|i| i.color == Rgba::new(0.5, 0.25, 1.0, 1.0)));
        assert_eq!(
            Rgba::rgb(1.0, 0.5, 0.0).tinted(Rgba::new(0.5, 1.0, 1.0, 0.5)),
            Rgba::new(0.5, 0.5, 0.0, 0.5)
        );
    }

    #[test]
    fn asset_refs_split_guid_and_part() {
        let m = MeshRef::new("abc#2");
        assert_eq!((m.guid(), m.part()), ("abc", Some("2")));
        let t = TextureRef::new("abc");
        assert_eq!((t.guid(), t.part()), ("abc", None));
        assert!(ScriptRef::default().is_none());
    }
}
