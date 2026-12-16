//! What the renderer draws for a scene: for each enabled camera, its view (lights, sky,
//! quality, post-processing) and the meshes it sees. The editor's Game view and the player
//! share it, so a game looks the same in both.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};
use umbara_assets::identity::Same;

use glam::{Mat4, Quat, Vec3};
use umbara_assets::shader::{Lighting as ShaderLighting, Stage};
use umbara_assets::{
    AssetCache, AssetSource, ImageData, MaterialData, MeshData, PropertyValue, SurfaceMode,
};
use umbara_render::probes::ProbeImage;
use umbara_render::{
    AmbientMode, AmbientOcclusion, AntiAliasing, Clear, Clouds, DrawItem, Environment, Fog,
    FogMode, Light, LightCookie, LightKind, LightShadow, Material, Post, PostEffect, Probe,
    Quality, Renderer, Shading, ShadowFilter, Skinning, SkyMode, Surface, Target, Texture,
    Tonemapper, Upscaler, View, Wind, WindSphere, srgb_to_linear,
};
use umbara_scene::components::{
    Camera, CameraTarget, ClearFlags, Color, ColorGradingEffect, DepthOfFieldMode, ExposureMode,
    FocusDistanceMode, Light as LightComponent, LightKind as SceneLightKind, LodGroup,
    MeshRenderer, PostProfile, ProbeMode, ProbeRefresh, ReflectionProbe, ShadowType,
    Tonemapper as SceneTonemapper, WindZone, WindZoneMode,
};
use umbara_scene::settings::{
    self, GraphicsSettings, Lighting, QualityLevel, ShadowFiltering, ShadowQuality,
};
use umbara_scene::{Entity, EntityMap, EntitySet, Scene, WorldPass};

/// A colour in linear light.
pub fn linear(c: Color) -> Vec3 {
    Vec3::new(
        srgb_to_linear(c.r),
        srgb_to_linear(c.g),
        srgb_to_linear(c.b),
    )
}

/// One camera's part of a frame.
pub struct CameraDraw {
    pub view: View,
    pub items: Vec<DrawItem>,
    /// What it leaves out though the scene has it (out of its view, casting no shadow it
    /// shows): not drawn, but kept ready on the GPU (uploaded, its pipelines made when a scene
    /// starts), so it doesn't stop the frame it comes into view. Left out of the GPU's
    /// caches instead, it was dropped after a while unseen, and uploaded again on its return.
    pub resident: Vec<DrawItem>,
    /// Its part of the image: x, y, width, height from 0 to 1, from the top left.
    pub rect: [f32; 4],
    /// The render texture it draws into (its GUID and size) instead of the screen.
    pub texture: Option<(String, [u32; 2])>,
    pub entity: Entity,
}

/// A baked probe read: the file's bytes it came from, the image and its number.
type ReadProbe = (Same<Vec<u8>>, Arc<ProbeImage>, u64);

/// What a scene's frames keep from one to the next: where things were (for motion vectors),
/// materials and probes already resolved, and the render textures cameras draw into.
#[derive(Default)]
pub struct FrameState {
    /// Seconds of frames drawn: shaders' time.
    time: f32,
    /// Goes up at each scene change ([`FrameState::reset`]): the renderer's state kept by
    /// entity (realtime probes' captures, particles) is keyed with it, as the next scene's
    /// entities take the last one's numbers.
    epoch: u64,
    prev: EntityMap<Mat4>,
    /// The realtime light probe groups' light, as the renderer last read it back (by the
    /// group's entity).
    gi: HashMap<u64, Vec<f32>>,
    materials: HashMap<u64, Arc<Material>>,
    /// Mesh renderers' materials as resolved, by (material, texture over it); good while the
    /// asset cache's file generation is `resolved_generation` and the generated assets they
    /// read are as they were.
    resolved: HashMap<u64, Vec<ResolvedMaterial>>,
    resolved_generation: u64,
    /// Baked probes read: the file's bytes they came from, the image and its number (which
    /// tells the renderer one version from another).
    probes: HashMap<String, ReadProbe>,
    probes_read: u64,
    profiles: HashMap<String, (Same<String>, PostProfile)>,
    /// What's laid along the scene's splines.
    spline_meshes: crate::splines::SplineMeshes,
    texts_3d: crate::text3d::Texts3D,
    terrains: crate::terrain::Terrains,
    textures: HashMap<String, Option<Target>>,
    /// Skinned meshes' bone entities, by entity: found by path once, again when the scene's
    /// hierarchy or the paths change.
    bone_paths: HashMap<Entity, BonePaths>,
    /// Skinned meshes' bones last frame, for their motion.
    last_bones: EntityMap<Vec<Mat4>>,
    /// Skinned meshes' joints' boxes, by mesh (kept alive, so its address stays its own).
    joint_bounds: HashMap<usize, (Arc<MeshData>, JointBounds)>,
    /// Meshes with morph targets as each entity mixes them: the mesh and weights they were
    /// mixed from, and the result (mixed again only when either changes).
    morphed: HashMap<Entity, Morphed>,
    /// Their joints' boxes, when skinned too: by entity, the mix they were found for (each
    /// mix is a mesh of its own, so it isn't kept by mesh as `joint_bounds` is).
    morph_joints: EntityMap<(Arc<MeshData>, JointBounds)>,
    /// Vertex caches' data by GUID (read again when the project's files change), and the
    /// files' generation they were read at.
    vertex_caches: HashMap<String, Option<Arc<umbara_assets::vertex_cache::VertexCacheData>>>,
    caches_generation: u64,
    /// Meshes played by vertex caches, by entity: what they were posed from (the mesh's and
    /// the cache's addresses, the samples and how far between) and the result.
    cached: EntityMap<(CacheKey, Arc<MeshData>)>,
    /// Which of a cache's points each of a mesh's vertices is, by the mesh and the cache
    /// (kept alive with them, so their addresses stay theirs).
    cache_maps: HashMap<(usize, usize), CacheMap>,
    /// When each entity's vertex cache started playing (frames' time).
    cache_clocks: EntityMap<f32>,
    /// Surface Attachments' holds on their surfaces, by entity.
    attachments: EntityMap<Attachment>,
    /// Frames drawn, for realtime probes that capture every frame.
    probe_frame: u64,
    /// The realtime probes' captures cameras were given everything for (by the probe's key:
    /// the capture's number). A capture due is drawn from what its camera is given, so the
    /// frame one is due leaves nothing out.
    probes_given: HashMap<String, u64>,
    /// Lines' and trails' ribbons, by entity: what they were made from (hashed), and the
    /// mesh (made again only when that changes).
    ribbons: HashMap<Entity, (u64, Arc<MeshData>)>,
    /// Ribbons' own materials, tinted by their colours (vertex colours on), by the material's
    /// address: the material and its tinted copy.
    tinted_ribbons: HashMap<usize, (Arc<Material>, Arc<Material>)>,
    /// Mesh renderers as resolved, by entity: drawn again as they were while the component
    /// and the assets stay the same (only where they are changes).
    renderers: EntityMap<Resolved>,
    /// Each mesh's key, shared by every renderer of it: the renderer compares keys by pointer
    /// first (a key each, as they were, compared letter by letter when sorting).
    mesh_keys: HashMap<String, Arc<str>>,
    /// Each place a camera drew last frame (a render texture, or the screen's nth): which
    /// camera, from where, looking where. Another there, or the same far away, is a cut.
    last_cameras: HashMap<CameraPlace, (Entity, Vec3, Vec3)>,
    /// Frames gathered (what `renderers` were last seen in).
    gathered: u64,
    lod_levels: LodLevels,
    batches: StaticBatches,
    /// The scene's baked occlusion culling, as read.
    occlusion: Option<BakedOcclusion>,
    lightmap: Option<BakedLightmap>,
    /// Meshes with lightmap coordinates made for them (by the mesh's address): the mesh,
    /// unwrapped, and its key.
    unwrapped: HashMap<usize, Unwrapped>,
    /// What occlusion culling left out of the last frame's cameras (or drew only the shadow
    /// of).
    occlusion_culled: usize,
    /// A free view (the editor's Scene view) culled as a camera there would be.
    occlusion_preview: bool,
    /// Previewing a camera's culling (one selected): where it is and its view-projection, so
    /// the free view leaves out what that camera wouldn't draw.
    occlusion_camera: Option<(Vec3, Mat4)>,
    /// Seconds the particle systems are drawn as they were that long ago (a capture
    /// replaying their last moments, which its views never simulated).
    particles_back: f64,
}

/// A scene's baked occlusion culling, read: the data (none if it couldn't be read) and each
/// occludee's bit by entity (found again when the hierarchy changes).
/// A mesh unwrapped for its lightmap: the mesh it was made from, the result, and its key.
type Unwrapped = (Same<MeshData>, Arc<MeshData>, Arc<str>);

/// A scene's baked lightmaps, read: its image and where each object's lightmap is in it (by
/// entity id).
struct BakedLightmap {
    guid: String,
    texture: Option<Texture>,
    rects: HashMap<u64, [f32; 4]>,
}

struct BakedOcclusion {
    guid: String,
    data: Option<Arc<umbara_assets::occlusion::OcclusionData>>,
    structure: u64,
    bits: EntityMap<u32>,
}

/// Static batching: the meshes of entities marked Static (batching) merged, by material,
/// layer, how they take shadows and decals and where they are (cells of [`BATCH_CELL`]
/// meters, so what's out of view is still left out). Made on the first frame and again when
/// one of them changes (switched off, its renderer changed: they promised not to). One that
/// moves is left out from then on, drawn alone: merged again wherever it went, it would have
/// its batch made and sent to the GPU again every frame it moves.
#[derive(Default)]
struct StaticBatches {
    on: bool,
    made: bool,
    /// What each member was merged as: its renderer and matrix.
    members: EntityMap<(MeshRenderer, Mat4)>,
    /// Marked for batching but left out (blended, in a LOD group, skinned…): drawn alone.
    left_out: EntitySet,
    /// Each batch: its layer, what draws it and its entities.
    batches: Vec<(u8, DrawItem, Vec<Entity>)>,
    /// The asset cache's file generation they were made at, and the generated assets read.
    generation: u64,
    generated: GeneratedRead,
    /// The shaders' globals their materials took (kept while those stay).
    globals: GlobalsRead,
    /// Marked for batching but moved since they were merged: left out, drawn alone.
    moved: EntitySet,
}

/// The side of the cells static batches are made by, in meters.
const BATCH_CELL: f32 = 64.0;

/// A mesh renderer resolved: the component and the asset cache's generation it was resolved
/// from, the draw item it made, and the frame it was last drawn in.
struct Resolved {
    renderer: MeshRenderer,
    /// The asset cache's file generation, and the generated assets read.
    generation: u64,
    generated: GeneratedRead,
    /// The shaders' globals its material took, and the renderer's own values it was resolved
    /// with.
    globals: GlobalsRead,
    overrides: Option<std::collections::BTreeMap<String, umbara_scene::ShaderValue>>,
    item: DrawItem,
    seen: u64,
}

/// A material as resolved: its renderer's material name, its asset key, what it became and
/// the generated assets read making it.
type ResolvedMaterial = (String, String, Arc<Material>, GeneratedRead);

/// The generated assets something was made from, and their [`generated::stamp`] then: it holds
/// while that stays the same (a 3D text changing doesn't touch what never read it).
#[derive(Clone, Default)]
struct GeneratedRead(Vec<String>, u64);

impl GeneratedRead {
    fn of(read: Vec<String>) -> Self {
        let stamp = if read.is_empty() {
            0
        } else {
            umbara_assets::generated::stamp(read.iter().map(String::as_str))
        };
        GeneratedRead(read, stamp)
    }

    fn holds(&self) -> bool {
        self.0.is_empty()
            || umbara_assets::generated::stamp(self.0.iter().map(String::as_str)) == self.1
    }
}

type Globals = std::collections::BTreeMap<String, umbara_scene::ShaderValue>;

/// The shaders' globals something was resolved with: those its materials took, with their
/// values, and the others (no property of theirs: their values don't matter). It holds while
/// the globals are those, the ones taken with the same values: a global a script sets each
/// frame (a time of day) only makes again what reads it, not every renderer and batch.
#[derive(Clone, Default)]
struct GlobalsRead {
    took: Vec<(String, umbara_scene::ShaderValue)>,
    ignored: Vec<String>,
}

impl GlobalsRead {
    fn holds(&self, globals: &Globals) -> bool {
        self.took.len() + self.ignored.len() == globals.len()
            && self.took.iter().all(|(n, v)| globals.get(n) == Some(v))
            && self.ignored.iter().all(|n| globals.contains_key(n))
    }

    /// Taken by any of several (a batch's members).
    fn merge(&mut self, other: &GlobalsRead, globals: &Globals) {
        for (n, v) in &other.took {
            if !self.took.iter().any(|(t, _)| t == n) {
                self.took.push((n.clone(), v.clone()));
            }
        }
        self.ignored = globals
            .keys()
            .filter(|n| !self.took.iter().any(|(t, _)| t == *n))
            .cloned()
            .collect();
    }
}

/// A mesh mixed by morph weights: the mesh and weights, and the result.
type Morphed = (Arc<MeshData>, Vec<f32>, Arc<MeshData>);

/// What a vertex cache's pose was made from: the mesh's and the cache's addresses, the
/// samples either side and how far between (its bits).
type CacheKey = (usize, usize, usize, usize, u32);

/// A mesh and a vertex cache, and which point each of the mesh's vertices is.
type CacheMap = (
    Arc<MeshData>,
    Arc<umbara_assets::vertex_cache::VertexCacheData>,
    Arc<Vec<Option<u32>>>,
);

/// Where a Surface Attachment holds its surface: what it was found on (the target, the
/// entity's Transform then, the target's mesh), the triangle and the point in it, and where
/// the entity is from that point's frame.
struct Attachment {
    target: Entity,
    local: umbara_scene::components::Transform,
    mesh: Arc<MeshData>,
    triangle: usize,
    barycentric: Vec3,
    offset: Mat4,
}

type JointBounds = Arc<Vec<Option<(Vec3, Vec3)>>>;

/// Where a skin's bones were found.
struct BonePaths {
    structure: u64,
    root: Entity,
    /// The paths' hash, to see when they change.
    paths: u64,
    bones: Vec<Option<Entity>>,
}

impl FrameState {
    /// A state whose frames start at `time` seconds (shaders' time: wind, scrolling).
    pub fn at(time: f32) -> FrameState {
        FrameState {
            time,
            ..FrameState::default()
        }
    }

    /// Forgets where things were: the next frame shows no motion (after a scene change).
    pub fn reset(&mut self) {
        self.prev.clear();
        // Made again for the next scene, whose entities have the last one's numbers: kept,
        // its static geometry where the last one's moved was left out of the batches.
        self.batches = StaticBatches {
            on: self.batches.on,
            ..StaticBatches::default()
        };
        // Its cameras cut to (none drew there).
        self.last_cameras.clear();
        self.epoch += 1;
        // Kept by entity: the next scene's entities have the last one's numbers.
        self.gi.clear();
        self.last_bones.clear();
        self.bone_paths.clear();
        self.morphed.clear();
        self.morph_joints.clear();
        self.cached.clear();
        self.cache_clocks.clear();
        self.attachments.clear();
        self.renderers.clear();
        self.probes_given.clear();
        // Kept by an asset's address or key: the last scene's, kept alive by these (its
        // meshes' joint boxes and lightmap unwraps, ribbons' tinted materials, materials as
        // resolved) for the rest of the session otherwise.
        self.joint_bounds.clear();
        self.cache_maps.clear();
        self.tinted_ribbons.clear();
        self.unwrapped.clear();
        self.materials.clear();
        self.resolved.clear();
    }

    /// The particle systems drawn as they were `seconds` ago (their births spread evenly over
    /// their run): 0 draws them as they are.
    pub fn set_particles_back(&mut self, seconds: f64) {
        self.particles_back = seconds.max(0.0);
    }

    /// Static batching on (as a game plays) or off (the editor's views, editing).
    pub fn set_static_batching(&mut self, on: bool) {
        if self.batches.on != on {
            self.batches = StaticBatches {
                on,
                ..StaticBatches::default()
            };
        }
    }

    /// What occlusion culling left out of the last frame (or drew only the shadow of).
    pub fn occlusion_culled(&self) -> usize {
        self.occlusion_culled
    }

    /// Reads the scene's occlusion culling again (it was baked again).
    pub fn forget_occlusion(&mut self) {
        self.occlusion = None;
    }

    /// A free view ([`free_view_items`]) culled as a camera where it is would be.
    pub fn set_occlusion_preview(&mut self, on: bool) {
        self.occlusion_preview = on;
    }

    /// While previewing, cull as a camera at `eye` with view-projection `view_proj` would
    /// (its occlusion cell and its frustum) instead of as one where the free view is. None:
    /// where the free view is.
    pub fn set_occlusion_camera(&mut self, camera: Option<(Vec3, Mat4)>) {
        self.occlusion_camera = camera;
    }

    /// The static batches drawn: how many, and how many entities they hold.
    pub fn static_batches(&self) -> (usize, usize) {
        (self.batches.batches.len(), self.batches.members.len())
    }
}

/// The image's size and the seconds since the last frame: what a frame depends on besides
/// the scene.
#[derive(Clone, Copy, Debug)]
pub struct FrameInput {
    pub size: [u32; 2],
    pub dt: f32,
}

/// The project's graphics settings as the renderer takes them.
pub fn quality(g: &GraphicsSettings) -> Quality {
    let shadow_resolution = match g.shadows {
        ShadowQuality::Off => 0,
        ShadowQuality::Low => 1024,
        ShadowQuality::Medium => 2048,
        ShadowQuality::High => 4096,
    };
    Quality {
        render_scale: g.scale(),
        upscaler: match g.upscaler {
            settings::Upscaler::Bilinear => Upscaler::Bilinear,
            settings::Upscaler::DittoSr => Upscaler::DittoSr,
            settings::Upscaler::Point => Upscaler::Point,
        },
        sharpness: g.dittosr_sharpness.clamp(0.0, 1.0),
        // The camera's own (`cameras`).
        anti_aliasing: AntiAliasing::None,
        taa_history: 0.9,
        taa_clip: 1.25,
        msaa: 1,
        // These come from the post-processing a camera's volumes make (`camera_look`).
        ambient_occlusion: AmbientOcclusion::Off,
        ambient_occlusion_quality: 1,
        shadow_resolution,
        shadow_cascades: g.cascades(),
        shadow_distance: g.shadow_distance.max(1.0),
        cascade_split: g.split(),
        soft_shadows: g.shadow_filtering != ShadowFiltering::Hard,
        shadow_softness: g.softness(),
        ssr: false,
        ray_tracing: g.ray_tracing,
        ray_traced_shadows: g.ray_traced_shadows,
        reflection_probes: g.reflection_probes,
        bloom: false,
        occlusion_culling: g.occlusion_culling,
        oit: g.order_independent_transparency,
        light_layers: g.light_layers,
        subsurface: g.subsurface_scattering,
        texture_reduction: g.texture_quality.reduction(),
    }
}

/// A camera's anti-aliasing as the renderer takes it.
pub fn anti_aliasing(a: settings::AntiAliasing) -> AntiAliasing {
    match a {
        settings::AntiAliasing::None => AntiAliasing::None,
        settings::AntiAliasing::Fxaa => AntiAliasing::Fxaa,
        settings::AntiAliasing::Smaa => AntiAliasing::Smaa,
        settings::AntiAliasing::Taa => AntiAliasing::Taa,
    }
}

/// What a profile turns on in a view's quality: its ambient occlusion (method and quality),
/// screen-space reflections and bloom.
pub fn profile_quality(q: &mut Quality, p: &PostProfile) {
    let ao = &p.ambient_occlusion;
    q.ambient_occlusion = if ao.enabled && ao.intensity > 0.0 {
        match ao.mode {
            settings::AmbientOcclusion::Off => AmbientOcclusion::Off,
            settings::AmbientOcclusion::Gtao => AmbientOcclusion::Gtao,
            settings::AmbientOcclusion::Cortao => AmbientOcclusion::Cortao,
        }
    } else {
        AmbientOcclusion::Off
    };
    q.ambient_occlusion_quality = match ao.quality {
        QualityLevel::Low => 0,
        QualityLevel::Medium => 1,
        QualityLevel::High => 2,
    };
    q.ssr = p.reflections.enabled && p.reflections.intensity > 0.0;
    q.bloom = p.bloom.enabled && p.bloom.intensity > 0.0;
}

/// A profile with every effect off: what a camera without post-processing shows.
fn no_effects() -> PostProfile {
    PostProfile::default()
}

/// What the volumes make of the image of a camera at `at` that sees the volumes on `mask`'s
/// layers: the graphics settings' default profile with every volume reaching it blended over
/// (see [`umbara_scene::volume`]). Without post-processing (`on` false), no effects.
#[allow(clippy::too_many_arguments)]
pub fn camera_profile(
    scene: &Scene,
    at: Vec3,
    mask: u32,
    on: bool,
    graphics: &GraphicsSettings,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
) -> PostProfile {
    if !on {
        return no_effects();
    }
    let base = graphics.post_profile.0.as_str();
    let mut acc = profile(src, cache, state, base).unwrap_or_default();
    for (r, w, overrides) in umbara_scene::volume::volumes_at(scene, at, mask) {
        let guid = if r.is_none() { base } else { r.0.as_str() };
        if let Some(mut p) = profile(src, cache, state, guid) {
            // What scripts set on this volume, on its copy of the profile.
            umbara_scene::volume::apply_overrides(&mut p, &overrides);
            umbara_scene::volume::blend(&mut acc, &p, w);
            umbara_scene::volume::blend_effects(&mut acc.custom, &p.custom, w);
        }
    }
    acc
}

/// A camera's finish: the post-processing its volumes make (see [`camera_profile`]), what
/// they turn on in `quality`, and the project's post-processing shaders they apply. A depth of
/// field that takes its focus from the camera takes `camera_focus` (the camera's *Focus
/// Distance*; none, as the editor's view has: the volume's).
#[allow(clippy::too_many_arguments)]
pub fn camera_look(
    scene: &Scene,
    at: Vec3,
    mask: u32,
    on: bool,
    camera_focus: Option<f32>,
    graphics: &GraphicsSettings,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    quality: &mut Quality,
) -> (Post, Vec<PostEffect>) {
    let p = camera_profile(scene, at, mask, on, graphics, src, cache, state);
    profile_quality(quality, &p);
    let effects = p
        .custom
        .iter()
        .filter(|e| e.enabled && e.intensity > 0.0 && !e.material.0.is_empty())
        .filter_map(|e| {
            let data = cache.material(src, &e.material.0)?;
            let m = material(src, cache, state, &data);
            m.custom
                .as_ref()
                .is_some_and(|c| c.shader.stage == Stage::Post)
                .then(|| PostEffect {
                    material: m.clone(),
                    weight: e.intensity.min(1.0),
                })
        })
        .collect();
    let mut out = post(&p);
    if p.depth_of_field.focus_distance_mode == FocusDistanceMode::Camera
        && let Some(f) = camera_focus
    {
        out.dof_focus_distance = f.max(0.01);
    }
    lookups(&mut out, &p, src, cache);
    (out, effects)
}

/// The finish's lookup tables loaded: tonemapping's (in Lookup mode) and colour grading's.
/// One that isn't a LUT (not `size²` × `size`) is left out.
fn lookups(out: &mut Post, p: &PostProfile, src: &dyn AssetSource, cache: &mut AssetCache) {
    let mut load = |r: &umbara_scene::components::TextureRef, contribution: f32| {
        if r.is_none() || contribution <= 0.0 {
            return None;
        }
        let t = texture(src, cache, &r.0)?;
        umbara_assets::lut::side(t.image.width, t.image.height)?;
        Some(umbara_render::Lookup {
            texture: t,
            contribution: contribution.min(1.0),
        })
    };
    let t = &p.tonemapping;
    if t.enabled && t.mode == SceneTonemapper::Lookup {
        out.tonemap_lookup = load(&t.lookup, t.contribution);
    }
    let g = &p.color_grading;
    if g.enabled {
        out.grading_lookup = load(&g.lookup, g.lookup_contribution);
    }
}

/// The key materials find a render texture by.
fn render_texture_key(guid: &str) -> String {
    format!("rt:{guid}")
}

/// A texture reference as the renderer takes it: a render texture (drawn by a camera), an
/// image file or an image inside a model.
fn texture(src: &dyn AssetSource, cache: &mut AssetCache, r: &str) -> Option<Texture> {
    if r.is_empty() {
        return None;
    }
    if cache.render_texture(src, r).is_some() {
        static PLACEHOLDER: OnceLock<Arc<ImageData>> = OnceLock::new();
        let image = PLACEHOLDER
            .get_or_init(|| {
                Arc::new(ImageData {
                    width: 1,
                    height: 1,
                    rgba: vec![255; 4],
                    ..Default::default()
                })
            })
            .clone();
        return Some(Texture {
            key: render_texture_key(r),
            image,
            import: Default::default(),
        });
    }
    let (image, import) = cache.texture(src, r)?;
    // A sprite frame shares its sheet's texture (the material picks the frame's part).
    let key = umbara_assets::material::sprite_frame(r).map_or(r, |(guid, _)| guid);
    Some(Texture {
        key: key.to_owned(),
        image,
        import,
    })
}

/// A material as the renderer takes it: its shader resolved, colours in linear light,
/// textures loaded. The same material (and images) gives the same `Arc`, so the GPU keeps what
/// it made for it. A shader that can't be read or doesn't compile draws magenta (and the
/// editor's console says why).
fn material(
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    data: &MaterialData,
) -> Arc<Material> {
    let decl = cache
        .shader(src, &data.shader)
        .ok()
        .filter(|d| umbara_render::custom::check_cached(d).is_ok());
    let Some(decl) = decl else {
        return error_material();
    };
    // Every texture property's image (the built-in shaders use theirs by name below).
    let maps: Vec<Option<Texture>> = decl
        .textures()
        .map(|p| texture(src, cache, data.texture(&p.name)))
        .collect();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{data:?}").hash(&mut h);
    // A shader edited while the game runs: the same material, drawn with the new code.
    if !decl.builtin {
        umbara_render::custom::shader_key(&decl).hash(&mut h);
    }
    for t in maps.iter().flatten() {
        (Arc::as_ptr(&t.image) as usize).hash(&mut h);
        t.key.hash(&mut h);
    }
    let key = h.finish();
    if let Some(m) = state.materials.get(&key) {
        return m.clone();
    }
    let surface = match data.surface {
        SurfaceMode::Opaque => Surface::Opaque,
        SurfaceMode::Cutout => Surface::Cutout,
        SurfaceMode::Transparent => Surface::Transparent,
        SurfaceMode::Fade => Surface::Fade,
        SurfaceMode::Additive => Surface::Additive,
    };
    let unlit = decl.lighting == ShaderLighting::Unlit;
    let mut m = Material {
        key: format!("{key:016x}"),
        shading: if unlit {
            Shading::Unlit
        } else {
            Shading::Standard
        },
        surface,
        cutoff: data.cutoff,
        double_sided: data.double_sided,
        same_back_faces: data.double_sided && data.back_faces == umbara_assets::BackFaces::Same,
        tiling: data.tiling,
        offset: data.offset,
        ..Default::default()
    };
    // Standard's switches, which every lit shader has (on where a shader lacks them).
    let toggle = |name: &str| {
        let value = decl.property(name).map(|p| decl.value(p, &data.properties));
        !matches!(value, Some(PropertyValue::Bool(false)))
    };
    m.specular_highlights = toggle("specular_highlights");
    m.reflections = toggle("reflections");
    // Standard's and Unlit's (a project shader reads `in.color` as it likes).
    m.vertex_colors = toggle("vertex_colors");
    if decl.builtin {
        // Standard and Unlit: their properties by name, defaults from the declaration.
        let value = |name: &str| decl.property(name).map(|p| decl.value(p, &data.properties));
        let float = |name: &str, d: f32| match value(name) {
            Some(PropertyValue::Float(f)) => *f,
            _ => d,
        };
        let color = |name: &str, d: [f32; 4]| match value(name) {
            Some(PropertyValue::Color(c)) => *c,
            _ => d,
        };
        let map = |name: &str| {
            decl.textures()
                .position(|p| p.name == name)
                .and_then(|i| maps.get(i).cloned().flatten())
        };
        let c = color("base_color", [1.0; 4]);
        let e = color("emission", [0.0, 0.0, 0.0, 1.0]);
        let intensity = float("emission_intensity", 1.0);
        m.base_color = [
            srgb_to_linear(c[0]),
            srgb_to_linear(c[1]),
            srgb_to_linear(c[2]),
            c[3],
        ];
        m.base_map = map("base_map");
        // A sprite frame as the main texture: the material's coordinates within its part.
        let [fx, fy, fw, fh] = cache.frame_rect(src, data.texture("base_map"));
        if [fx, fy, fw, fh] != [0.0, 0.0, 1.0, 1.0] {
            m.tiling = [m.tiling[0] * fw, m.tiling[1] * fh];
            m.offset = [m.offset[0] * fw + fx, m.offset[1] * fh + fy];
        }
        m.mask_map = map("mask_map");
        m.normal_map = map("normal_map");
        m.emission_map = map("emission_map");
        m.metallic = float("metallic", 0.0).clamp(0.0, 1.0);
        m.smoothness = float("smoothness", 0.5).clamp(0.0, 1.0);
        m.occlusion = float("occlusion", 1.0).clamp(0.0, 1.0);
        m.normal_scale = float("normal_scale", 1.0);
        if matches!(value("subsurface"), Some(PropertyValue::Bool(true))) {
            let c = color("subsurface_color", [0.9, 0.35, 0.25, 1.0]);
            m.subsurface = Some(umbara_render::Subsurface {
                color: [
                    srgb_to_linear(c[0]),
                    srgb_to_linear(c[1]),
                    srgb_to_linear(c[2]),
                ],
                spread: float("subsurface_spread", 0.5).clamp(0.0, 1.0),
                thickness: float("thickness", 0.8).clamp(0.0, 1.0),
            });
        }
        m.layers = standard_layers(value);
        let l = &m.layers;
        if l.clearcoat.is_some() || l.transmission.is_some() {
            m.layers_map = map("layers_map");
        }
        m.emission = [
            srgb_to_linear(e[0]) * intensity,
            srgb_to_linear(e[1]) * intensity,
            srgb_to_linear(e[2]) * intensity,
        ];
    } else {
        m.custom = Some(umbara_render::custom::CustomMaterial::new(
            decl.clone(),
            decl.pack(&data.properties),
            maps,
            decl.constants(&data.properties),
        ));
    }
    let m = Arc::new(m);
    if state.materials.len() > 4096 {
        state.materials.clear();
    }
    state.materials.insert(key, m.clone());
    m
}

/// Standard's layers from its properties (`value` gives one by name, its default if the
/// material doesn't set it): each on with its toggle, colours in linear light.
fn standard_layers<'a>(value: impl Fn(&str) -> Option<&'a PropertyValue>) -> umbara_render::Layers {
    use umbara_render as r;
    let on = |name: &str| matches!(value(name), Some(PropertyValue::Bool(true)));
    let float = |name: &str, d: f32| match value(name) {
        Some(PropertyValue::Float(f)) if f.is_finite() => *f,
        _ => d,
    };
    let rgb = |name: &str| match value(name) {
        Some(PropertyValue::Color(c)) => [c[0], c[1], c[2]].map(srgb_to_linear),
        _ => [1.0; 3],
    };
    r::Layers {
        clearcoat: on("clearcoat").then(|| r::Clearcoat {
            strength: float("clearcoat_strength", 1.0).clamp(0.0, 1.0),
            smoothness: float("clearcoat_smoothness", 0.9).clamp(0.0, 1.0),
        }),
        sheen: on("sheen").then(|| r::Sheen {
            color: rgb("sheen_color"),
            roughness: float("sheen_roughness", 0.5).clamp(0.0, 1.0),
        }),
        anisotropy: on("anisotropy").then(|| r::Anisotropy {
            strength: float("anisotropy_strength", 0.5).clamp(0.0, 1.0),
            rotation: float("anisotropy_rotation", 0.0).to_radians(),
        }),
        transmission: on("transmission").then(|| r::Transmission {
            amount: float("transmission_amount", 1.0).clamp(0.0, 1.0),
            thickness: float("transmission_thickness", 0.0).max(0.0),
            attenuation_color: rgb("attenuation_color"),
            attenuation_distance: float("attenuation_distance", 1.0).max(0.0),
        }),
        specular: on("specular").then(|| r::Specular {
            strength: float("specular_strength", 1.0).clamp(0.0, 1.0),
            color: rgb("specular_color"),
        }),
        ior: float("ior", 1.5).max(1.0),
    }
}

/// What a material whose shader is missing or broken draws: plain magenta, unlit.
fn error_material() -> Arc<Material> {
    static ERROR: OnceLock<Arc<Material>> = OnceLock::new();
    ERROR
        .get_or_init(|| {
            Arc::new(Material {
                key: "shader error".to_owned(),
                shading: Shading::Unlit,
                base_color: [1.0, 0.0, 1.0, 1.0],
                ..Default::default()
            })
        })
        .clone()
}

/// The scene's sun in linear light (its direction of travel, colour × intensity), or a soft
/// default when it has none.
pub fn sun(scene: &Scene) -> (Vec3, Vec3) {
    sun_in(scene, &scene.world_pass())
}

fn sun_in(scene: &Scene, pass: &WorldPass) -> (Vec3, Vec3) {
    scene
        .pass_with::<LightComponent>(pass)
        .into_iter()
        .find_map(|e| {
            let light = scene.get_ref::<LightComponent>(e)?;
            (light.enabled && light.kind == SceneLightKind::Directional).then(|| {
                let dir = pass
                    .matrix(e)
                    .transform_vector3(Vec3::NEG_Z)
                    .normalize_or(Vec3::NEG_Y);
                (dir, linear(light.color) * light.intensity)
            })
        })
        .unwrap_or((Vec3::new(-0.3, -1.0, -0.4).normalize(), Vec3::splat(0.4)))
}

/// The wind the scene's wind zones blow `seconds` in (each swelling and dropping with its
/// pulses), for the view's [`umbara_render::View::wind`].
pub fn wind(scene: &Scene, seconds: f32) -> Wind {
    wind_in(scene, &scene.world_pass(), seconds)
}

fn wind_in(scene: &Scene, pass: &WorldPass, seconds: f32) -> Wind {
    let mut wind = Wind::default();
    for e in scene.pass_with::<WindZone>(pass) {
        let Some(z) = scene.get_ref::<WindZone>(e) else {
            continue;
        };
        if !z.enabled {
            continue;
        }
        let m = pass.matrix(e);
        let strength = z.strength_at(seconds);
        match z.mode {
            WindZoneMode::Directional => {
                let forward = m.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z);
                wind.direction += forward * strength;
                wind.turbulence += z.turbulence.max(0.0);
            }
            WindZoneMode::Spherical => wind.spheres.push(WindSphere {
                position: m.w_axis.truncate(),
                radius: z.radius.max(0.0),
                strength,
                turbulence: z.turbulence.max(0.0),
            }),
        }
    }
    wind
}

/// A scene's lighting settings as the renderer takes them.
pub fn environment(
    lighting: &Lighting,
    sun: (Vec3, Vec3),
    src: &dyn AssetSource,
    cache: &mut AssetCache,
) -> Environment {
    let l = lighting;
    Environment {
        sky: match l.sky {
            settings::SkyMode::Physical => SkyMode::Physical,
            settings::SkyMode::Procedural => SkyMode::Procedural,
            settings::SkyMode::Gradient => SkyMode::Gradient,
            settings::SkyMode::Hdri => SkyMode::Hdri,
            settings::SkyMode::Color => SkyMode::Color,
        },
        sky_tint: linear(l.sky_tint),
        ground: linear(l.ground_color),
        atmosphere: l.atmosphere.max(0.0),
        sun_size: l.sun_size.max(0.0),
        haze: l.haze.max(0.0),
        clouds: l.clouds.then(|| {
            let (sin, cos) = l.cloud_wind_direction.to_radians().sin_cos();
            Clouds {
                coverage: l.cloud_coverage.clamp(0.0, 1.0),
                density: l.cloud_density.max(0.0),
                height: l.cloud_height,
                thickness: l.cloud_thickness.max(1.0),
                wind: glam::Vec2::new(sin, cos) * l.cloud_wind_speed,
                shadows: l.cloud_shadows.clamp(0.0, 1.0),
            }
        }),
        gradient_top: linear(l.gradient_top),
        gradient_horizon: linear(l.gradient_horizon),
        gradient_bottom: linear(l.gradient_bottom),
        hdri: texture(src, cache, &l.hdri.0),
        hdri_rotation: l.hdri_rotation.to_radians(),
        hdri_exposure: 2f32.powf(l.hdri_exposure),
        sky_color: linear(l.sky_color),
        ambient: match l.ambient {
            settings::AmbientMode::Sky => AmbientMode::Sky,
            settings::AmbientMode::Gradient => AmbientMode::Gradient,
            settings::AmbientMode::Color => AmbientMode::Color,
        },
        ambient_intensity: l.ambient_intensity.max(0.0),
        ambient_color: linear(l.ambient_color),
        reflection_intensity: l.reflection_intensity.max(0.0),
        fog: l.fog.then(|| Fog {
            mode: match l.fog_mode {
                settings::FogMode::Linear => FogMode::Linear,
                settings::FogMode::Exponential => FogMode::Exponential,
                settings::FogMode::ExponentialSquared => FogMode::ExponentialSquared,
            },
            color: linear(l.fog_color),
            density: l.fog_density.max(0.0),
            start: l.fog_start,
            end: l.fog_end.max(l.fog_start + 0.01),
        }),
        sun,
    }
}

/// The scene's enabled lights, their shadows filtered as `filtering` says (each its own, or
/// all the same).
pub fn lights(scene: &Scene, filtering: ShadowFiltering) -> Vec<Light> {
    lights_in(scene, &scene.world_pass(), filtering, &mut |_| None)
}

/// [`lights`], and the pictures they shine through (their cookies), for the view's
/// [`umbara_render::View::cookies`].
pub fn lights_with_cookies(
    scene: &Scene,
    filtering: ShadowFiltering,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
) -> (Vec<Light>, Vec<Texture>) {
    lights_and_cookies(scene, &scene.world_pass(), filtering, src, cache)
}

fn lights_and_cookies(
    scene: &Scene,
    pass: &WorldPass,
    filtering: ShadowFiltering,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
) -> (Vec<Light>, Vec<Texture>) {
    let mut refs: Vec<String> = Vec::new();
    let mut cookies: Vec<Texture> = Vec::new();
    let lights = lights_in(scene, pass, filtering, &mut |r| {
        if let Some(i) = refs.iter().position(|x| x == r) {
            return u16::try_from(i).ok();
        }
        let t = texture(src, cache, r)?;
        refs.push(r.to_owned());
        cookies.push(t);
        u16::try_from(cookies.len() - 1).ok()
    });
    (lights, cookies)
}

/// The scene's lights in `pass`; `cookie` gives a cookie's index among the view's (by its
/// texture reference).
fn lights_in(
    scene: &Scene,
    pass: &WorldPass,
    filtering: ShadowFiltering,
    cookie: &mut dyn FnMut(&str) -> Option<u16>,
) -> Vec<Light> {
    let mut out = Vec::new();
    for e in scene.pass_with::<LightComponent>(pass) {
        let Some(l) = scene.get_ref::<LightComponent>(e) else {
            continue;
        };
        if !l.enabled || l.intensity <= 0.0 {
            continue;
        }
        let m = pass.matrix(e);
        let kind = match l.kind {
            SceneLightKind::Directional => LightKind::Directional,
            SceneLightKind::Point => LightKind::Point,
            SceneLightKind::Spot => LightKind::Spot,
            SceneLightKind::Area => LightKind::Area,
            SceneLightKind::Disc => LightKind::Disc,
            SceneLightKind::Tube => LightKind::Tube,
            SceneLightKind::Pyramid => LightKind::Pyramid,
            SceneLightKind::Box => LightKind::Box,
        };
        // A NaN angle (a scene edited by hand) is 1 degree: as the inner one's bound, clamp
        // panics on it.
        let spot = if l.spot_angle.is_nan() {
            1.0
        } else {
            l.spot_angle.clamp(1.0, 179.0)
        };
        let outer = (spot * 0.5).to_radians();
        let inner = (l.inner_spot_angle.max(0.0).min(spot) * 0.5).to_radians();
        let filter = match l.shadows {
            ShadowType::None => None,
            _ if filtering == ShadowFiltering::Hard => Some(ShadowFilter::Hard),
            _ if filtering == ShadowFiltering::Soft => Some(ShadowFilter::Soft),
            _ if filtering == ShadowFiltering::Pcss => Some(ShadowFilter::Pcss),
            ShadowType::Hard => Some(ShadowFilter::Hard),
            ShadowType::Soft => Some(ShadowFilter::Soft),
            ShadowType::Pcss => Some(ShadowFilter::Pcss),
        };
        out.push(Light {
            kind,
            position: m.transform_point3(Vec3::ZERO),
            direction: m.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Z),
            // Intensity 1: a white surface facing the light shows the light's colour (the
            // shader's diffuse is albedo / π, physically; game lights count in these units).
            color: linear(l.color) * l.intensity * std::f32::consts::PI,
            range: l.range.max(0.01),
            inner_cos: inner.cos(),
            outer_cos: outer.cos(),
            right: m.transform_vector3(Vec3::X).normalize_or(Vec3::X),
            size: l.area_size.max(glam::Vec2::ZERO),
            layers: l.light_layers,
            cookie: if l.cookie.0.is_empty() || matches!(kind, LightKind::Point | LightKind::Tube) {
                None
            } else {
                cookie(&l.cookie.0).map(|index| LightCookie {
                    index,
                    size: l.cookie_size.max(glam::Vec2::splat(0.01)),
                })
            },
            shadow: filter.map(|filter| LightShadow {
                filter,
                strength: l.shadow_strength.clamp(0.0, 1.0),
                bias: l.shadow_bias.max(0.0),
                normal_bias: l.shadow_normal_bias.max(0.0),
                size: match kind {
                    LightKind::Directional => l.light_size.max(0.0).to_radians(),
                    // Its rectangle's or disc's own size (half its sides, on average).
                    LightKind::Area | LightKind::Disc => {
                        (l.area_size.x + l.area_size.y).max(0.0) * 0.25
                    }
                    // A tube's: a quarter of its length, and its thickness.
                    LightKind::Tube => (l.area_size.x * 0.25 + l.area_size.y * 0.5).max(0.0),
                    _ => l.light_size.max(0.0),
                },
                contact: if l.contact_shadows {
                    l.contact_shadow_length.max(0.0)
                } else {
                    0.0
                },
            }),
        });
    }
    out
}

/// An animation clip (`.uanim`) by GUID, for Animation components.
pub fn animation_clip(
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    guid: &str,
) -> Option<umbara_scene::animation::AnimationClip> {
    // An animation inside a model: `GUID#aN`.
    if let Some((model, part)) = guid.split_once('#') {
        let index: usize = part.strip_prefix('a')?.parse().ok()?;
        let model = cache.model(src, model).ok()?;
        return model_clip(&model, index);
    }
    let text = cache.text(src, guid)?;
    umbara_scene::animation::AnimationClip::from_ron(&text).ok()
}

/// An animator controller (`.uanimator`) by GUID, for Animator components.
pub fn animator(
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    guid: &str,
) -> Option<umbara_scene::animator::AnimatorController> {
    let text = cache.text(src, guid)?;
    umbara_scene::animator::AnimatorController::from_ron(&text).ok()
}

/// A physics material (`.uphysmat`) by GUID, for colliders.
pub fn physics_material(
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    guid: &str,
) -> Option<umbara_scene::components::PhysicsMaterial> {
    let text = cache.text(src, guid)?;
    umbara_scene::components::PhysicsMaterial::from_ron(&text).ok()
}

/// A post-processing profile by GUID, read once (again when its file changes).
fn profile(
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    guid: &str,
) -> Option<PostProfile> {
    let text = cache.text(src, guid)?;
    if let Some((same, p)) = state.profiles.get(guid)
        && same.is(&text)
    {
        return Some(p.clone());
    }
    let p = PostProfile::from_ron(&text).ok()?;
    state
        .profiles
        .insert(guid.to_owned(), (Same::of(&text), p.clone()));
    Some(p)
}

/// A post-processing profile as the renderer takes it: effects that are off leave the image
/// as it is.
/// `table` as last made, if it's the same: the renderer uploads curves again only when what
/// it's given is another (it's told them apart by address), not every frame.
fn same_curves(table: Vec<[f32; 4]>) -> Arc<Vec<[f32; 4]>> {
    static KEPT: std::sync::Mutex<Vec<Arc<Vec<[f32; 4]>>>> = std::sync::Mutex::new(Vec::new());
    let Ok(mut kept) = KEPT.lock() else {
        return Arc::new(table);
    };
    if let Some(same) = kept.iter().find(|t| ***t == table) {
        return same.clone();
    }
    // A few profiles' (cameras with their own).
    if kept.len() >= 8 {
        kept.remove(0);
    }
    let t = Arc::new(table);
    kept.push(t.clone());
    t
}

pub fn post(p: &PostProfile) -> Post {
    let mut out = Post {
        tonemapper: Tonemapper::None,
        auto_exposure: false,
        exposure: 0.0,
        bloom_intensity: 0.0,
        vignette_intensity: 0.0,
        ao_intensity: 0.0,
        ssr_intensity: 0.0,
        ..Post::default()
    };
    let t = &p.tonemapping;
    if t.enabled {
        out.tonemapper = match t.mode {
            SceneTonemapper::None => Tonemapper::None,
            SceneTonemapper::Neutral => Tonemapper::Neutral,
            SceneTonemapper::Agx => Tonemapper::Agx,
            SceneTonemapper::Aces => Tonemapper::Aces,
            SceneTonemapper::Lookup => Tonemapper::Lookup,
        };
    }
    let e = &p.exposure;
    if e.enabled {
        out.auto_exposure = e.mode == ExposureMode::Automatic;
        out.exposure = e.compensation;
        out.auto_min = e.min_ev;
        out.auto_max = e.max_ev.max(e.min_ev);
        out.adaptation_speed = e.adaptation_speed.max(0.0);
    }
    let l = &p.local_exposure;
    if l.enabled {
        out.local_exposure = l.strength.clamp(0.0, 1.0);
        out.local_exposure_limit = l.limit.clamp(0.5, 4.0);
    }
    let b = &p.bloom;
    if b.enabled {
        out.bloom_intensity = b.intensity.max(0.0);
        out.bloom_threshold = b.threshold.max(0.0);
        out.bloom_scatter = b.scatter.clamp(0.0, 1.0);
        out.bloom_tint = linear(b.tint);
    }
    let c = &p.color_adjustments;
    if c.enabled {
        out.temperature = c.temperature.clamp(-1.0, 1.0);
        out.tint = c.tint.clamp(-1.0, 1.0);
        out.contrast = c.contrast.clamp(-1.0, 1.0);
        out.saturation = c.saturation.clamp(-1.0, 1.0);
        out.shadows_tint = linear(c.shadows_tint);
        out.highlights_tint = linear(c.highlights_tint);
    }
    let g = &p.color_grading;
    if g.enabled {
        // Curves as they come (straight, or none): not sampled.
        let plain = ColorGradingEffect::default();
        let curved = [
            (&g.master_curve, &plain.master_curve),
            (&g.red_curve, &plain.red_curve),
            (&g.green_curve, &plain.green_curve),
            (&g.blue_curve, &plain.blue_curve),
            (&g.hue_vs_hue, &plain.hue_vs_hue),
            (&g.hue_vs_saturation, &plain.hue_vs_saturation),
            (&g.luminance_vs_saturation, &plain.luminance_vs_saturation),
        ]
        .iter()
        .any(|(c, none)| c != none && !c.keys.is_empty());
        out.grading = Some(umbara_render::Grading {
            mixer: [g.red_out, g.green_out, g.blue_out],
            lift: g.lift,
            gamma: g.gamma.max(Vec3::splat(0.01)),
            gain: g.gain.max(Vec3::ZERO),
            hue_shift: g.hue_shift,
            curves: curved.then(|| same_curves(g.curve_table())),
            samples: ColorGradingEffect::CURVE_SAMPLES,
        });
    }
    let v = &p.vignette;
    if v.enabled {
        out.vignette_intensity = v.intensity.clamp(0.0, 1.0);
        out.vignette_smoothness = v.smoothness.clamp(0.01, 1.0);
        out.vignette_color = linear(v.color);
        out.vignette_rounded = v.rounded;
    }
    let ca = &p.chromatic_aberration;
    if ca.enabled {
        out.chromatic_aberration = ca.intensity.clamp(0.0, 1.0);
    }
    let ao = &p.ambient_occlusion;
    if ao.enabled {
        out.ao_intensity = ao.intensity.max(0.0);
        out.ao_radius = ao.radius.max(0.01);
        out.ao_denoise = ao.denoise;
        out.ao_half = ao.resolution == umbara_scene::components::AoResolution::Half;
    }
    let steps = |q: QualityLevel| match q {
        QualityLevel::Low => 16,
        QualityLevel::Medium => 32,
        QualityLevel::High => 64,
    };
    let r = &p.reflections;
    if r.enabled {
        out.ssr_intensity = r.intensity.max(0.0);
        out.ssr_distance = r.distance.max(0.5);
        out.ssr_steps = steps(r.quality);
        out.ssr_thickness = r.thickness.max(0.01);
        out.ssr_max_roughness = r.max_roughness.clamp(0.01, 1.0);
        out.ssr_blur = r.blur.clamp(0.0, 1.0);
        out.ssr_ray_traced = r.tracing == settings::ReflectionTracing::RayTraced;
    }
    let g = &p.global_illumination;
    if g.enabled && g.intensity > 0.0 {
        use umbara_scene::components::GiResolution;
        out.ssgi = Some(umbara_render::Ssgi {
            intensity: g.intensity.clamp(0.0, 4.0) * g.diffuse_reflectance.clamp(0.0, 1.0),
            divisor: match g.resolution {
                GiResolution::Full => 1,
                GiResolution::Half => 2,
                GiResolution::Third => 3,
                GiResolution::Quarter => 4,
            },
            rays: g.rays.clamp(1, 8),
            steps: g.steps.clamp(4, 32),
            radius: g.radius.max(0.1),
            thickness: g.thickness.max(0.01),
            radiance_clamp: g.radiance_clamp.max(0.1),
            max_distance: g.max_distance.clamp(1.0, 60000.0),
            refine: g.refine_hits,
            hit_rejection: g.hit_rejection.clamp(0.0, 1.0),
            spatial_radius: g.spatial_radius.clamp(1.0, 2.0),
            temporal: g
                .temporal_smoothing
                .then_some(g.temporal_weight.clamp(0.0, 0.95)),
            ambient: (g.ambient_override && g.ambient_removal > 0.0 && !g.debug).then_some((
                g.ambient_removal.clamp(0.0, 1.0),
                g.ambient_reflectance.clamp(0.0, 1.0),
            )),
            keep_shadows: g.keep_shadows.clamp(0.0, 1.0),
            debug: g.debug,
        });
    }
    let d = &p.depth_of_field;
    if d.enabled {
        out.dof_focus_distance = d.focus_distance.max(0.01);
        out.dof_samples = steps(d.quality);
        match d.mode {
            DepthOfFieldMode::Manual => {
                out.dof_focus_range = d.focus_range.max(0.0);
                out.dof_near_transition = d.near_transition.max(0.01);
                out.dof_far_transition = d.far_transition.max(0.01);
                out.dof_near_radius = d.near_blur.clamp(0.0, 64.0);
                out.dof_radius = d.far_blur.clamp(0.0, 64.0);
            }
            DepthOfFieldMode::Physical => {
                out.dof_physical = true;
                // 0: the camera's own.
                out.dof_focal_length = if d.focal_length > 0.0 {
                    d.focal_length.clamp(1.0, 2000.0)
                } else {
                    0.0
                };
                out.dof_aperture = d.aperture.clamp(0.5, 64.0);
                out.dof_radius = d.max_blur.clamp(0.0, 64.0);
            }
        }
    }
    if p.motion_blur.enabled {
        out.motion_blur = p.motion_blur.intensity.clamp(0.0, 1.0);
    }
    if p.sharpening.enabled {
        out.sharpening = p.sharpening.sharpness.clamp(0.0, 1.0);
    }
    let fog = &p.volumetric_fog;
    if fog.enabled {
        out.fog_density = fog.density.max(0.0);
        out.fog_height = fog.base_height;
        out.fog_falloff = fog.height_falloff.max(0.0);
        out.fog_anisotropy = fog.anisotropy.clamp(-0.95, 0.95);
        out.fog_tint = linear(fog.tint);
        out.fog_ambient = fog.sky_light.max(0.0);
        out.fog_local_lights = fog.local_lights.max(0.0);
        out.fog_distance = fog.max_distance.max(1.0);
        out.fog_steps = match fog.quality {
            QualityLevel::Low => 16,
            QualityLevel::Medium => 32,
            QualityLevel::High => 64,
        };
    }
    let g = &p.god_rays;
    if g.enabled {
        out.godrays_intensity = g.intensity.max(0.0);
        out.godrays_threshold = g.threshold.max(0.0);
        out.godrays_length = g.ray_length.clamp(0.0, 1.0);
        out.godrays_decay = g.decay.clamp(0.0, 1.0);
        out.godrays_samples = match g.quality {
            QualityLevel::Low => 32,
            QualityLevel::Medium => 64,
            QualityLevel::High => 96,
        };
        out.godrays_tint = linear(g.tint);
    }
    out
}

/// The scene's baked reflection probes.
pub fn probes(
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
) -> Vec<Probe> {
    probes_in(scene, &scene.world_pass(), src, cache, state)
}

fn probes_in(
    scene: &Scene,
    pass: &WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
) -> Vec<Probe> {
    let mut out = Vec::new();
    state.probe_frame += 1;
    for e in scene.pass_with::<ReflectionProbe>(pass) {
        let Some(p) = scene.get::<ReflectionProbe>(e) else {
            continue;
        };
        if !p.enabled {
            continue;
        }
        let (scale, _, center) = pass.matrix(e).to_scale_rotation_translation();
        let (image, realtime, key) = match p.mode {
            ProbeMode::Realtime => {
                let n = match p.refresh {
                    ProbeRefresh::OnStart => 0,
                    ProbeRefresh::EveryFrame => state.probe_frame,
                    ProbeRefresh::ViaScripting => scene
                        .get::<umbara_scene::components::ProbeRenders>(e)
                        .map_or(0, |r| r.0),
                };
                (
                    None,
                    Some(n),
                    format!("realtime:{}", entity_key(e, state.epoch)),
                )
            }
            ProbeMode::Baked => {
                let guid = &p.baked.0;
                let Some(bytes) = cache.probe(src, guid) else {
                    continue;
                };
                let (image, id) = match state.probes.get(guid) {
                    Some((same, img, n)) if same.is(&bytes) => (img.clone(), *n),
                    _ => {
                        let Ok(img) = ProbeImage::from_bytes(&bytes) else {
                            continue;
                        };
                        let img = Arc::new(img);
                        state.probes_read += 1;
                        let n = state.probes_read;
                        state
                            .probes
                            .insert(guid.clone(), (Same::of(&bytes), img.clone(), n));
                        (img, n)
                    }
                };
                (Some(image), None, format!("{guid}:{id}"))
            }
        };
        out.push(Probe {
            image,
            realtime,
            blend: p.blend_distance.max(0.0),
            key,
            center,
            half_size: (p.size * scale.abs() * 0.5).max(Vec3::splat(0.01)),
            box_projection: p.box_projection,
            importance: p.importance,
            intensity: p.intensity.max(0.0),
            culling_mask: p.culling_mask,
        });
    }
    out
}

/// Where a camera draws: a render texture (its GUID), or the screen (the nth drawn there).
type CameraPlace = (Option<String>, usize);

/// Marks the cameras that cut since last frame (see [`View::cut`]): drawn where another
/// camera drew, or where none did, or jumped (further than a fast car goes in a frame, or
/// turned round). `last` is where each drew last frame, made this frame's.
fn cuts(cams: &mut [CameraDraw], last: &mut HashMap<CameraPlace, (Entity, Vec3, Vec3)>) {
    const JUMP: f32 = 10.0;
    let turned = 90f32.to_radians().cos();
    let before = std::mem::take(last);
    let mut screen = 0;
    for c in cams {
        let place = match &c.texture {
            Some((guid, _)) => (Some(guid.clone()), 0),
            None => {
                screen += 1;
                (None, screen - 1)
            }
        };
        let eye = c.view.eye;
        let forward = c
            .view
            .view
            .inverse()
            .transform_vector3(Vec3::NEG_Z)
            .normalize_or_zero();
        c.view.cut = match before.get(&place) {
            Some(&(e, at, looked)) => {
                e != c.entity || at.distance(eye) > JUMP || looked.dot(forward) < turned
            }
            None => true,
        };
        last.insert(place, (c.entity, eye, forward));
    }
}

/// `key` as an `Arc` every user of it shares.
fn shared_key(keys: &mut HashMap<String, Arc<str>>, key: &str) -> Arc<str> {
    if let Some(k) = keys.get(key) {
        return k.clone();
    }
    let k: Arc<str> = key.into();
    keys.insert(key.to_owned(), k.clone());
    k
}

/// A drawable mesh renderer, before cameras pick theirs.
struct Object {
    entity: Entity,
    layer: u8,
    item: DrawItem,
    /// A static batch: its index (its entity is none of them).
    batch: Option<usize>,
}

/// What picking returns for an entity (0 is nothing).
pub fn entity_id(e: Entity) -> u32 {
    e.id().wrapping_add(1)
}

/// Every enabled mesh renderer on an active entity whose mesh can be found, except those
/// `hidden` says (the editor's hidden ones). Their last positions come from `state`.
fn objects(
    scene: &Scene,
    pass: &WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    hidden: &dyn Fn(Entity) -> bool,
) -> Vec<Object> {
    // What's laid along splines, made (again) before it's drawn.
    {
        let _s = umbara_assets::profile::scope("Frame: Spline Meshes");
        state.spline_meshes.update(scene, src, cache);
        state.texts_3d.update(scene, src, cache);
        state.terrains.update(scene, src, cache);
    }
    read_lightmap(scene, src, state);
    // As many as last frame (no growing a vector of thousands, copied each time it does).
    let mut out = Vec::with_capacity(state.renderers.len() + state.batches.batches.len() + 16);
    let mut posed = EntityMap::default();
    let mut morphed = EntitySet::default();
    state.gathered += 1;
    let frame = state.gathered;
    if state.batches.on {
        let _s = umbara_assets::profile::scope("Frame: Static Batches");
        let b = &mut state.batches;
        for (&e, (_, model)) in &b.members {
            if pass.active(e) && pass.matrix(e) != *model {
                b.moved.insert(e);
            }
        }
        if !state.batches.made || !batches_hold(scene, pass, cache, state, hidden) {
            make_batches(scene, pass, src, cache, state, hidden);
        }
    }
    let walking = umbara_assets::profile::scope("Frame: Renderers");
    // What draws, in hierarchy order: what has a renderer, a 3D text or a terrain (found by
    // the component, not by looking at every entity).
    let drawn = {
        use umbara_scene::components::{Terrain, Text3D};
        let world = scene.world();
        let mut with_renderer = world.query::<(Entity, &MeshRenderer)>();
        let mut with_text = world.query::<(Entity, &Text3D)>();
        let mut with_terrain = world.query::<(Entity, &Terrain)>();
        pass.active_in_order(
            with_renderer
                .iter()
                .map(|(e, _)| e)
                .chain(with_text.iter().map(|(e, _)| e))
                .chain(with_terrain.iter().map(|(e, _)| e)),
        )
    };
    // The same for every renderer this frame.
    let generation = cache.file_generation();
    // Splines with a mesh (most scenes have none: then no renderer asks).
    let splines = scene
        .world()
        .query::<&umbara_scene::spline::SplineMesh>()
        .iter()
        .next()
        .is_some();
    // What each is read through, borrowed once for the walk (not looked up an entity at a
    // time, three times over).
    let world = scene.world();
    let read = world.view::<(
        Option<&MeshRenderer>,
        Option<&umbara_scene::MaterialOverrides>,
        Option<&umbara_scene::components::Layer>,
    )>();
    for e in drawn {
        // A 3D text or a terrain without a renderer of its own: drawn as one, with its mesh.
        let made;
        let (own, overridden, layer) = read.get(e).unwrap_or((None, None, None));
        let layer = layer.map_or(0, |l| l.0);
        let mr: &MeshRenderer = match own {
            Some(r) => r,
            None => match crate::text3d::renderer(scene, e)
                .or_else(|| crate::terrain::renderer(scene, e))
            {
                Some(t) => {
                    made = t;
                    &made
                }
                None => continue,
            },
        };
        // Along a spline: the mesh made from it.
        let along;
        let along_spline = if splines {
            umbara_scene::spline::renderer_mesh(scene, e)
        } else {
            None
        };
        let mr: &MeshRenderer = match along_spline {
            Some(name) => {
                along = MeshRenderer {
                    mesh: umbara_scene::components::MeshRef::new(name),
                    ..mr.clone()
                };
                &along
            }
            None => mr,
        };
        if !mr.enabled || hidden(e) {
            continue;
        }
        if state.batches.on {
            // Drawn in its batch.
            if state.batches.members.contains_key(&e) {
                continue;
            }
            // Marked since the batches were made: made again next frame (if a mesh renderer
            // of its own: 3D texts and terrains aren't batched).
            if own.is_some() && !state.batches.left_out.contains(&e) && scene.statics(e).batching {
                state.batches.made = false;
            }
        }
        let model = pass.matrix(e);
        let prev_model = state.prev.get(&e).copied().unwrap_or(model);
        // As it was resolved: the same component, the same assets, the same values set over
        // its material (the shaders' globals, its own).
        if let Some(r) = state.renderers.get_mut(&e)
            && r.generation == generation
            && r.generated.holds()
            && r.globals.holds(&scene.shader_globals)
            && r.renderer == *mr
            && match (overridden, &r.overrides) {
                (None, None) => true,
                (Some(o), Some(m)) => o.0 == *m,
                _ => false,
            }
        {
            r.seen = frame;
            let mut item = r.item.clone();
            item.model = model;
            item.prev_model = prev_model;
            out.push(Object {
                entity: e,
                layer,
                item,
                batch: None,
            });
            continue;
        }
        let watch = cache.watch_generated();
        let Some(mut mesh) = cache.mesh(src, &mr.mesh.0) else {
            cache.watched(watch);
            continue;
        };
        // Mixed by blend shapes or played by a vertex cache, it changes without the renderer
        // changing: a mesh of its own on the GPU.
        let (deformed, how) = deformed_mesh(scene, src, cache, state, e, &mesh);
        let morphs = mesh.has_morphs() || how.is_some();
        let mesh_key = how.map(|how| format!("{}@{how}{}", mr.mesh.0, e.to_bits()));
        mesh = deformed;
        morphed.insert(e);
        // Skinned: the GPU poses the bind pose by the bones.
        let skin = if mesh.is_skinned() {
            skinning(scene, pass, src, cache, state, e, &mesh)
        } else {
            None
        };
        if let Some(s) = &skin {
            posed.insert(e, s.bones.clone());
        }
        let overrides = scene
            .get_ref::<umbara_scene::MaterialOverrides>(e)
            .map(|o| o.0.clone());
        // Plain: no morphs, no skin (what changes without the component changing). Kept to
        // draw again, with the values set over its material it was made with.
        let plain = !morphs && skin.is_none();
        let (material, globals) = if overrides.is_some() || !scene.shader_globals.is_empty() {
            let own = overrides.clone().unwrap_or_default();
            changed_material(src, cache, state, mr, &scene.shader_globals, &own)
        } else {
            let m = resolved_material(src, cache, state, &mr.material.0, &mr.texture.0);
            (m, GlobalsRead::default())
        };
        let generated = GeneratedRead::of(cache.watched(watch));
        let item = DrawItem {
            mesh_key: match mesh_key {
                Some(own) => own.into(),
                None => shared_key(&mut state.mesh_keys, &mr.mesh.0),
            },
            mesh,
            material,
            model,
            prev_model,
            tint: linear(mr.color).extend(1.0).to_array(),
            cast_shadows: mr.cast_shadows,
            receive_shadows: mr.receive_shadows,
            receive_decals: mr.receive_decals,
            id: entity_id(e),
            skin,
            light: None,
            lightmap: None,
            shadow_only: false,
            layer: scene.layer(e),
            light_layers: mr.light_layers,
            probe_anchor: None,
        };
        if plain {
            state.renderers.insert(
                e,
                Resolved {
                    renderer: (*mr).clone(),
                    generation: cache.file_generation(),
                    generated,
                    globals,
                    overrides,
                    item: item.clone(),
                    seen: frame,
                },
            );
        } else {
            state.renderers.remove(&e);
        }
        out.push(Object {
            entity: e,
            layer: scene.layer(e),
            item,
            batch: None,
        });
    }
    state.renderers.retain(|_, r| r.seen == frame);
    drop(walking);
    let _s = umbara_assets::profile::scope("Frame: Probes & Lightmaps");
    for (i, (layer, item, _)) in state.batches.batches.iter().enumerate() {
        out.push(Object {
            entity: Entity::DANGLING,
            layer: *layer,
            item: item.clone(),
            batch: Some(i),
        });
    }
    state.last_bones = posed;
    state
        .bone_paths
        .retain(|e, _| state.last_bones.contains_key(e));
    state.morphed.retain(|e, _| morphed.contains(e));
    state.morph_joints.retain(|e, _| morphed.contains(e));
    state.cached.retain(|e, _| morphed.contains(e));
    state.cache_clocks.retain(|e, _| morphed.contains(e));
    anchor_probes(scene, pass, &mut out);
    light_from_probes(scene, pass, &state.gi, &mut out);
    apply_lightmaps(scene, state, &mut out);
    out
}

/// Each object whose renderer has a probe anchor (in the scene) reads its probes there.
fn anchor_probes(scene: &Scene, pass: &WorldPass, objects: &mut [Object]) {
    for o in objects {
        if o.batch.is_some() {
            continue;
        }
        let anchor = scene
            .get_ref::<MeshRenderer>(o.entity)
            .map(|r| r.probe_anchor)
            .filter(|&a| a != umbara_scene::components::EntityId(0))
            .and_then(|a| scene.entity(a));
        o.item.probe_anchor = anchor.map(|a| pass.matrix(a).w_axis.truncate());
    }
}

/// The realtime light probe groups' probes, where they are, to trace this frame.
pub fn gi_requests(scene: &Scene, pass: &WorldPass) -> Vec<umbara_render::GiProbes> {
    use umbara_scene::components::{LightProbeGroup, LightProbeMode};
    scene
        .pass_with::<LightProbeGroup>(pass)
        .into_iter()
        .filter_map(|e| {
            let g = scene
                .get_ref::<LightProbeGroup>(e)
                .filter(|g| g.enabled && g.mode == LightProbeMode::Realtime)?;
            let m = pass.matrix(e);
            let n = g.grid().iter().product::<u32>() as usize;
            let positions = (0..n)
                .map(|i| m.transform_point3(g.probe_position(i)))
                .collect();
            Some(umbara_render::GiProbes {
                key: e.to_bits().get(),
                positions: Arc::new(positions),
            })
        })
        .collect()
}

/// The nearest flat mirror (Planar Reflection) a view sees (by `mask`, its layers): its
/// reflection's view, drawn before the view's own.
pub fn planar_reflection(
    scene: &Scene,
    pass: &WorldPass,
    mask: u32,
    view: &View,
) -> Option<Box<umbara_render::PlanarView>> {
    use umbara_scene::components::PlanarReflection;
    let (e, p) = scene
        .pass_with::<PlanarReflection>(pass)
        .into_iter()
        .filter(|&e| {
            mask & (1u32 << (scene.layer(e) & 31)) != 0
                && scene.get_ref::<MeshRenderer>(e).is_some_and(|m| m.enabled)
        })
        .filter_map(|e| Some((e, scene.get::<PlanarReflection>(e).filter(|p| p.enabled)?)))
        .min_by(|a, b| {
            let d = |e: Entity| pass.matrix(e).w_axis.truncate().distance_squared(view.eye);
            d(a.0).total_cmp(&d(b.0))
        })?;
    let m = pass.matrix(e);
    let mirrored = view.mirrored(
        m.transform_point3(Vec3::ZERO),
        m.transform_vector3(Vec3::Y),
        p.clip_offset,
    );
    Some(Box::new(umbara_render::PlanarView {
        view: mirrored,
        mirror: entity_id(e),
        intensity: p.intensity,
        scale: p.resolution,
        blur: p.blur,
    }))
}

/// Each object inside a baked light probe group takes its light from the probes round its
/// centre, or its probe anchor (the first group it's in, in hierarchy order).
fn light_from_probes(
    scene: &Scene,
    pass: &WorldPass,
    traced: &HashMap<u64, Vec<f32>>,
    objects: &mut [Object],
) {
    use umbara_scene::components::{LightProbeGroup, LightProbeMode};
    // Borrowed, not copied (a group's baked light can be a megabyte), and only enabled ones.
    let groups: Vec<(Mat4, _, Option<&Vec<f32>>)> = scene
        .pass_with::<LightProbeGroup>(pass)
        .into_iter()
        .filter_map(|e| {
            let g = scene.get_ref::<LightProbeGroup>(e).filter(|g| g.enabled)?;
            let data = match g.mode {
                LightProbeMode::Baked => None,
                LightProbeMode::Realtime => Some(traced.get(&e.to_bits().get())?),
            };
            (g.enabled && (data.is_some() || g.is_baked()))
                .then(|| (pass.matrix(e).inverse(), g, data))
        })
        .collect();
    if groups.is_empty() {
        return;
    }
    for o in objects {
        let center = o.item.probe_anchor.unwrap_or_else(|| {
            let (lo, hi) = o.item.bounds();
            o.item.model.transform_point3((lo + hi) * 0.5)
        });
        o.item.light = groups
            .iter()
            .find_map(|(inv, g, data)| {
                let local = inv.transform_point3(center);
                match data {
                    Some(d) => g.sample_with(d, local),
                    None => g.sample(local),
                }
            })
            .map(Arc::new);
    }
}

/// The scene's baked lightmaps read into `state` (again when it's another bake).
fn read_lightmap(scene: &Scene, src: &dyn AssetSource, state: &mut FrameState) {
    let guid = scene.settings.lightmaps.data.0.as_str();
    if guid.is_empty() {
        state.lightmap = None;
        return;
    }
    if state.lightmap.as_ref().is_some_and(|l| l.guid == guid) {
        return;
    }
    let data = src
        .load_lightmap(guid)
        .and_then(|b| umbara_assets::lightmap::LightmapData::from_bytes(&b))
        .ok();
    state.lightmap = Some(BakedLightmap {
        guid: guid.to_owned(),
        texture: data.as_ref().map(|d| Texture {
            key: format!("lightmap:{guid}"),
            image: Arc::new(d.image()),
            import: umbara_assets::TextureImport {
                wrap: umbara_assets::TextureWrap::Clamp,
                mipmaps: false,
                ..Default::default()
            },
        }),
        rects: data
            .map(|d| d.objects.into_iter().collect())
            .unwrap_or_default(),
    });
}

/// Objects marked Static Lightmap with a place in the scene's lightmap: lit from it (their
/// mesh with lightmap coordinates, made if it has none), not by light probes.
fn apply_lightmaps(scene: &Scene, state: &mut FrameState, objects: &mut [Object]) {
    let Some(l) = &state.lightmap else {
        return;
    };
    if l.rects.is_empty() || l.texture.is_none() {
        return;
    }
    for o in objects.iter_mut() {
        if o.batch.is_some() || !scene.statics(o.entity).lightmap {
            continue;
        }
        let Some(rect) = l.rects.get(&scene.id(o.entity).0) else {
            continue;
        };
        o.item.lightmap = Some(*rect);
        o.item.light = None;
        if !umbara_assets::lightmap::has_lightmap_uvs(&o.item.mesh) {
            let key = Arc::as_ptr(&o.item.mesh) as usize;
            let fresh = state
                .unwrapped
                .get(&key)
                .is_some_and(|(same, _, _)| same.is(&o.item.mesh));
            if !fresh {
                let unwrapped = Arc::new(umbara_assets::lightmap::unwrap(&o.item.mesh));
                let name: Arc<str> = format!("{}@lightmap", o.item.mesh_key).into();
                state
                    .unwrapped
                    .insert(key, (Same::of(&o.item.mesh), unwrapped, name));
            }
            if let Some((_, mesh, name)) = state.unwrapped.get(&key) {
                o.item.mesh = mesh.clone();
                o.item.mesh_key = name.clone();
            }
        }
    }
}

/// The scene's realtime global illumination as a view takes it (`update`: that view traces
/// its probes), when it's on: over its GI volumes' boxes, when it has any.
pub fn realtime_gi(scene: &Scene, update: bool) -> Option<umbara_render::RealtimeGi> {
    let g = &scene.settings.realtime_gi;
    g.enabled.then(|| umbara_render::RealtimeGi {
        spacing: g.spacing.max(0.1),
        intensity: g.intensity.max(0.0),
        keep: g.smoothing.clamp(0.0, 0.99),
        update,
        bounds: gi_volumes(scene),
        per_pixel: g.mode == umbara_scene::settings::RealtimeGiMode::PerPixel,
    })
}

/// The box round the scene's enabled, active GI volumes (each turned and scaled with its
/// entity), if it has any.
fn gi_volumes(scene: &Scene) -> Option<(Vec3, Vec3)> {
    use umbara_scene::components::RealtimeGiVolume;
    let mut b: Option<(Vec3, Vec3)> = None;
    for e in scene.active_with::<RealtimeGiVolume>() {
        let Some(v) = scene.get::<RealtimeGiVolume>(e).filter(|v| v.enabled) else {
            continue;
        };
        let m = scene.global_matrix(e);
        for i in 0..8 {
            let corner = Vec3::new(
                if i & 1 == 0 { -0.5 } else { 0.5 },
                if i & 2 == 0 { -0.5 } else { 0.5 },
                if i & 4 == 0 { -0.5 } else { 0.5 },
            ) * v.size;
            let p = m.transform_point3(corner);
            b = Some(b.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
        }
    }
    b
}

impl FrameState {
    /// Forgets the lightmap read, so it's read again (baked again under the same name).
    pub fn forget_lightmap(&mut self) {
        self.lightmap = None;
    }

    /// The scene's baked lightmap (its image), when it has one.
    pub fn lightmap(&self) -> Option<Texture> {
        self.lightmap.as_ref().and_then(|l| l.texture.clone())
    }
}

/// The scene's baked occlusion culling read into `state` (again when it's another bake, and
/// its occludees found again when the hierarchy changes).
fn read_occlusion(scene: &Scene, src: &dyn AssetSource, state: &mut FrameState) {
    let guid = scene.settings.occlusion.data.0.as_str();
    if guid.is_empty() {
        state.occlusion = None;
        return;
    }
    if state.occlusion.as_ref().is_none_or(|o| o.guid != guid) {
        let data = src
            .load_occlusion(guid)
            .and_then(|b| umbara_assets::occlusion::OcclusionData::from_bytes(&b))
            .ok()
            .map(Arc::new);
        state.occlusion = Some(BakedOcclusion {
            guid: guid.to_owned(),
            data,
            structure: u64::MAX,
            bits: EntityMap::default(),
        });
    }
    if let Some(o) = &mut state.occlusion
        && o.structure != scene.structure()
    {
        o.structure = scene.structure();
        o.bits = o
            .data
            .iter()
            .flat_map(|d| d.occludees.iter().enumerate())
            .filter_map(|(i, id)| Some((scene.entity(umbara_scene::EntityId(*id))?, i as u32)))
            .collect();
    }
}

/// Whether the static batches still hold: their members active, shown, still marked, where
/// and as they were merged, from the same assets.
fn batches_hold(
    scene: &Scene,
    pass: &WorldPass,
    cache: &AssetCache,
    state: &FrameState,
    hidden: &dyn Fn(Entity) -> bool,
) -> bool {
    let b = &state.batches;
    b.generation == cache.file_generation()
        && b.generated.holds()
        && b.globals.holds(&scene.shader_globals)
        && b.members.iter().all(|(&e, (renderer, model))| {
            pass.active(e)
                && !hidden(e)
                && scene.statics(e).batching
                && !scene.has::<umbara_scene::MaterialOverrides>(e)
                && !(scene.statics(e).lightmap && state.lightmap.is_some())
                && pass.matrix(e) == *model
                && scene
                    .get_ref::<MeshRenderer>(e)
                    .is_some_and(|mr| *mr == *renderer)
        })
}

/// The static batches made again from what's marked for batching now (see [`StaticBatches`]).
fn make_batches(
    scene: &Scene,
    pass: &WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    hidden: &dyn Fn(Entity) -> bool,
) {
    /// What a batch is made by: the material (resolved, by address), layer and light layers,
    /// shadows and decals, tint, and cell.
    type Key = (usize, [u8; 2], [bool; 3], [u32; 4], [i32; 2]);
    /// A batch's material and its entities' meshes.
    type Parts = (Arc<Material>, Vec<(Entity, Arc<MeshData>)>);
    let watch = cache.watch_generated();
    // LOD groups choose what's drawn object by object: theirs are left alone.
    let in_lods: EntitySet = scene
        .world()
        .query::<(Entity, &LodGroup)>()
        .iter()
        .flat_map(|(e, _)| scene.subtree(e))
        .collect();
    let mut groups: std::collections::BTreeMap<Key, Parts> = std::collections::BTreeMap::new();
    let mut globals = GlobalsRead::default();
    let mut left_out = EntitySet::default();
    let mut members = EntityMap::default();
    for e in pass.active_entities() {
        if !scene.statics(e).batching || hidden(e) {
            continue;
        }
        let Some(mr) = scene.get::<MeshRenderer>(e) else {
            continue;
        };
        // Along a spline: the mesh made from it.
        let mesh_ref =
            umbara_scene::spline::renderer_mesh(scene, e).unwrap_or_else(|| mr.mesh.0.clone());
        let part = (|| {
            if !mr.enabled
                || state.batches.moved.contains(&e)
                || in_lods.contains(&e)
                || mr.probe_anchor != umbara_scene::components::EntityId(0)
                || scene.has::<umbara_scene::MaterialOverrides>(e)
                || (scene.statics(e).lightmap && state.lightmap.is_some())
            {
                return None;
            }
            let mesh = cache.mesh(src, &mesh_ref)?;
            if mesh.is_skinned() || mesh.has_morphs() || mesh.positions.is_empty() {
                return None;
            }
            // With the shaders' globals over it, as each would be drawn alone.
            let material = if scene.shader_globals.is_empty() {
                resolved_material(src, cache, state, &mr.material.0, &mr.texture.0)
            } else {
                let none = std::collections::BTreeMap::new();
                let (m, read) =
                    changed_material(src, cache, state, &mr, &scene.shader_globals, &none);
                globals.merge(&read, &scene.shader_globals);
                m
            };
            // Blended ones are sorted object by object; shaders of their own that move
            // vertices or read the object's space need it to be the object's.
            let own_space = material.custom.as_ref().is_some_and(|c| {
                c.shader.has_vertex
                    || ["in.local", "in.origin", "in.to_object", "in.eye"]
                        .iter()
                        .any(|w| c.shader.code.contains(w))
            });
            if material.blended() || own_space {
                return None;
            }
            Some((mesh, material))
        })();
        let Some((mesh, material)) = part else {
            left_out.insert(e);
            continue;
        };
        let model = pass.matrix(e);
        let center = model.transform_point3((mesh.min + mesh.max) * 0.5);
        let cell = [
            (center.x / BATCH_CELL).floor() as i32,
            (center.z / BATCH_CELL).floor() as i32,
        ];
        let tint = linear(mr.color).extend(1.0).to_array().map(f32::to_bits);
        let key: Key = (
            Arc::as_ptr(&material) as usize,
            [scene.layer(e), mr.light_layers],
            [mr.cast_shadows, mr.receive_shadows, mr.receive_decals],
            tint,
            cell,
        );
        groups
            .entry(key)
            .or_insert_with(|| (material.clone(), Vec::new()))
            .1
            .push((e, mesh));
        members.insert(e, (mr, model));
    }
    let mut batches = Vec::with_capacity(groups.len());
    for ((_, [layer, light_layers], [cast, receive, decals], tint, _), (material, parts)) in groups
    {
        let meshes: Vec<(&MeshData, Mat4)> =
            parts.iter().map(|(e, m)| (&**m, pass.matrix(*e))).collect();
        // By its place among them: made again, each takes the room of the one before it
        // there (a new key each time would leave the old ones on the GPU until let go).
        let mesh_key = format!("static-batch:{}", batches.len());
        batches.push((
            layer,
            DrawItem {
                mesh_key: mesh_key.into(),
                mesh: Arc::new(MeshData::merged(&meshes)),
                material,
                model: Mat4::IDENTITY,
                prev_model: Mat4::IDENTITY,
                tint: tint.map(f32::from_bits),
                cast_shadows: cast,
                receive_shadows: receive,
                receive_decals: decals,
                id: 0,
                skin: None,
                light: None,
                lightmap: None,
                shadow_only: false,
                layer,
                light_layers,
                probe_anchor: None,
            },
            parts.iter().map(|(e, _)| *e).collect(),
        ));
    }
    let generated = GeneratedRead::of(cache.watched(watch));
    let b = &mut state.batches;
    b.members = members;
    b.left_out = left_out;
    b.batches = batches;
    b.generation = cache.file_generation();
    b.generated = generated;
    globals.merge(&GlobalsRead::default(), &scene.shader_globals);
    b.globals = globals;
    b.made = true;
}

/// What lines and trails a view at `eye` draws: each a ribbon through its points, facing
/// the eye (or its entity's forward), its width and colour along it. `pass` is the scene's
/// (shared by everything a frame gathers: it walks every entity).
pub fn ribbon_draws(
    scene: &Scene,
    pass: &WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    eye: Vec3,
    shown: &dyn Fn(Entity) -> bool,
) -> Vec<DrawItem> {
    use umbara_scene::lines::{
        LineAlignment, LineRenderer, LineTextureMode, TrailPoints, TrailRenderer,
    };
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // Those with either, found by the component (most entities have neither).
    let with = pass.active_in_order(
        scene
            .pass_with::<LineRenderer>(pass)
            .into_iter()
            .chain(scene.pass_with::<TrailRenderer>(pass)),
    );
    for e in with {
        if !shown(e) {
            continue;
        }
        let m = pass.matrix(e);
        // Points, each with where it is along the ribbon (0 to 1), and how it looks.
        let (points, along, width, wcurve, gradient, intensity, material, facing, mode, shadows) =
            if let Some(l) = scene.get_ref::<LineRenderer>(e).filter(|l| l.enabled) {
                let mut pts: Vec<Vec3> = if l.world_space {
                    l.points.clone()
                } else {
                    l.points.iter().map(|p| m.transform_point3(*p)).collect()
                };
                if l.closed && pts.len() > 2 {
                    pts.push(pts[0]);
                }
                let mut d = vec![0.0f32];
                for w in pts.windows(2) {
                    d.push(d.last().copied().unwrap_or(0.0) + w[0].distance(w[1]));
                }
                let total = d.last().copied().unwrap_or(0.0).max(1e-6);
                let along: Vec<f32> = d.iter().map(|x| x / total).collect();
                let facing = (l.alignment == LineAlignment::TransformZ)
                    .then(|| m.transform_vector3(Vec3::Z).normalize_or(Vec3::Y));
                (
                    pts,
                    along,
                    l.width,
                    l.width_curve.clone(),
                    l.color.clone(),
                    l.intensity.max(0.0),
                    l.material.0.clone(),
                    facing,
                    l.texture_mode,
                    l.cast_shadows,
                )
            } else if let Some(t) = scene.get_ref::<TrailRenderer>(e).filter(|t| t.enabled) {
                let Some(tp) = scene.get_ref::<TrailPoints>(e) else {
                    continue;
                };
                let life = t.time.max(1e-3);
                // Newest first: the ribbon starts at the entity.
                let pts: Vec<Vec3> = tp.points.iter().rev().map(|p| p.0).collect();
                let along: Vec<f32> = tp.points.iter().rev().map(|p| p.1 / life).collect();
                let facing = (t.alignment == LineAlignment::TransformZ)
                    .then(|| m.transform_vector3(Vec3::Z).normalize_or(Vec3::Y));
                (
                    pts,
                    along,
                    t.width,
                    t.width_curve.clone(),
                    t.color.clone(),
                    t.intensity.max(0.0),
                    t.material.0.clone(),
                    facing,
                    t.texture_mode,
                    t.cast_shadows,
                )
            } else {
                continue;
            };
        if points.len() < 2 {
            continue;
        }
        seen.insert(e);
        // What the ribbon is made from, by the bits of its numbers (as many points as a
        // trail has: not written out as text).
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let bits = |v: Vec3| v.to_array().map(f32::to_bits);
        points.len().hash(&mut h);
        for p in &points {
            bits(*p).hash(&mut h);
        }
        for a in &along {
            a.to_bits().hash(&mut h);
        }
        width.to_bits().hash(&mut h);
        intensity.to_bits().hash(&mut h);
        format!("{wcurve:?}{gradient:?}{mode:?}").hash(&mut h);
        facing.map(bits).hash(&mut h);
        if facing.is_none() {
            bits(eye).hash(&mut h);
        }
        let key = h.finish();
        let mesh = match state.ribbons.get(&e) {
            Some((k, mesh)) if *k == key => mesh.clone(),
            _ => {
                let mesh = Arc::new(ribbon_mesh(
                    &points,
                    &along,
                    eye,
                    facing,
                    |t| {
                        let (c, a) = gradient.evaluate(t);
                        (
                            width * wcurve.evaluate(t),
                            (linear(c) * intensity).extend(a.clamp(0.0, 1.0)).to_array(),
                        )
                    },
                    mode == LineTextureMode::Tile,
                    width,
                    key,
                ));
                state.ribbons.insert(e, (key, mesh.clone()));
                mesh
            }
        };
        let material = if material.is_empty() {
            ribbon_material()
        } else {
            // Its own material, tinted by the ribbon's colours, its glow too (kept: the same
            // one each frame).
            let own = resolved_material(src, cache, state, &material, "");
            let at = Arc::as_ptr(&own) as usize;
            match state.tinted_ribbons.get(&at) {
                Some((was, tinted)) if Arc::ptr_eq(was, &own) => tinted.clone(),
                _ => {
                    let tinted = Arc::new(Material {
                        key: format!("{}+vertex colours", own.key),
                        vertex_colors: true,
                        vertex_emission: true,
                        ..(*own).clone()
                    });
                    state.tinted_ribbons.insert(at, (own, tinted.clone()));
                    tinted
                }
            }
        };
        out.push(DrawItem {
            mesh_key: format!("ribbon@{}", e.to_bits()).into(),
            mesh,
            material,
            model: Mat4::IDENTITY,
            prev_model: Mat4::IDENTITY,
            tint: [1.0; 4],
            cast_shadows: shadows,
            receive_shadows: false,
            receive_decals: false,
            id: entity_id(e),
            skin: None,
            light: None,
            lightmap: None,
            shadow_only: false,
            layer: scene.layer(e),
            light_layers: 1,
            probe_anchor: None,
        });
    }
    state.ribbons.retain(|e, _| seen.contains(e));
    out
}

/// A ribbon through `points` (in the world): two vertices at each, across it by its width,
/// facing `eye` (or `facing`); `look(t)` gives the width and colour at each's `along`.
#[allow(clippy::too_many_arguments)]
fn ribbon_mesh(
    points: &[Vec3],
    along: &[f32],
    eye: Vec3,
    facing: Option<Vec3>,
    look: impl Fn(f32) -> (f32, [f32; 4]),
    tile: bool,
    width: f32,
    revision: u64,
) -> MeshData {
    let n = points.len();
    let mut m = MeshData {
        revision,
        ..Default::default()
    };
    let mut dist = 0.0f32;
    for i in 0..n {
        let p = points[i];
        let prev = points[i.saturating_sub(1)];
        let next = points[(i + 1).min(n - 1)];
        let tangent = (next - prev).normalize_or(Vec3::Z);
        let normal = facing.unwrap_or_else(|| (eye - p).normalize_or(Vec3::Y));
        let side = tangent.cross(normal).normalize_or(Vec3::X);
        let t = along.get(i).copied().unwrap_or(0.0);
        let (w, color) = look(t);
        if i > 0 {
            dist += p.distance(prev);
        }
        let u = if tile { dist / width.max(1e-4) } else { t };
        for (s, v) in [(-0.5f32, 0.0f32), (0.5, 1.0)] {
            m.positions.push((p + side * w * s).to_array());
            m.normals.push(normal.to_array());
            m.tangents.push([side.x, side.y, side.z, 1.0]);
            m.uvs.push([u, v]);
            m.colors.push(color);
        }
        if i + 1 < n {
            let b = (i * 2) as u32;
            m.indices
                .extend_from_slice(&[b, b + 1, b + 2, b + 1, b + 3, b + 2]);
        }
    }
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in &m.positions {
        lo = lo.min(Vec3::from_array(*p));
        hi = hi.max(Vec3::from_array(*p));
    }
    m.min = lo;
    m.max = hi;
    m
}

/// What lines and trails without a material of their own draw with: unlit, see-through as
/// their colour says, from both sides.
fn ribbon_material() -> Arc<Material> {
    static RIBBON: OnceLock<Arc<Material>> = OnceLock::new();
    RIBBON
        .get_or_init(|| {
            Arc::new(Material {
                key: "ribbon".to_owned(),
                shading: Shading::Unlit,
                surface: Surface::Fade,
                double_sided: true,
                ..Default::default()
            })
        })
        .clone()
}

/// The decals a view lays (on the GPU): each enabled one on an active entity `shown`, as its
/// box, colour and picture (its material's main colour and picture, when it has one).
pub fn decal_draws(
    scene: &Scene,
    pass: &WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    shown: &dyn Fn(Entity) -> bool,
) -> Vec<umbara_render::DecalDraw> {
    use umbara_scene::decal::Decal;
    let mut out = Vec::new();
    for e in scene.pass_with::<Decal>(pass) {
        let Some(d) = scene.get_ref::<Decal>(e) else {
            continue;
        };
        if !d.enabled || !shown(e) {
            continue;
        }
        let size = d.size.max(Vec3::splat(1e-3));
        let c = linear(d.color);
        let mut color = [c.x, c.y, c.z, d.opacity.clamp(0.0, 1.0)];
        let mut texture_ref = d.texture.0.clone();
        // A material of its own: its main colour and picture.
        if !d.material.0.is_empty()
            && let Some(m) = cache.material(src, &d.material.0)
        {
            if let Some(umbara_assets::shader::PropertyValue::Color(mc)) =
                m.properties.get("base_color")
            {
                let lc = linear(umbara_scene::components::Color::rgb(mc[0], mc[1], mc[2]));
                color = [
                    lc.x * color[0],
                    lc.y * color[1],
                    lc.z * color[2],
                    mc[3] * color[3],
                ];
            }
            if let Some(umbara_assets::shader::PropertyValue::Texture(t)) =
                m.properties.get("base_map")
                && !t.is_empty()
            {
                texture_ref = t.clone();
            }
        }
        out.push(umbara_render::DecalDraw {
            world: scene.global_matrix(e) * Mat4::from_scale(size),
            color,
            texture: texture(src, cache, &texture_ref),
        });
    }
    out
}

/// `draws` as they were `back` seconds ago: run that much less, with as many fewer births as
/// an even rate would have had, but the scripts' emissions born when they were made (all of
/// those made by then, none made later). The emissions stay: their particles, born as the
/// replay reaches them, take their colour, place and speed.
pub fn rewind_particles(draws: &mut [umbara_render::ParticleDraw], back: f64) {
    if back <= 0.0 {
        return;
    }
    for d in draws {
        let then = (d.time - back).max(0.0);
        let even = if d.time > 0.0 {
            (d.born as f64 * then / d.time).floor() as u64
        } else {
            0
        };
        let made = |m: &&umbara_render::ParticleEmission| m.time <= then && then > 0.0;
        let least = d
            .emissions
            .iter()
            .filter(made)
            .map(|m| m.first + u64::from(m.count))
            .max()
            .unwrap_or(0);
        let most = d
            .emissions
            .iter()
            .filter(|m| !made(m))
            .map(|m| m.first)
            .min()
            .unwrap_or(d.born);
        d.born = even.min(most).max(least).min(d.born);
        d.time = then;
    }
}

/// How long a capture at the end of a scene's run replays its particle systems for, so their
/// particles are there as the game had them: their longest life, at most `limit` seconds and
/// no longer than they've run.
pub fn particles_replay(scene: &Scene, limit: f64) -> f64 {
    use umbara_scene::particles::{ParticleSystem, Particles};
    let mut longest = 0.0f64;
    for e in scene.active_with::<ParticleSystem>() {
        let (Some(s), Some(st)) = (
            scene.get_ref::<ParticleSystem>(e),
            scene.get_ref::<Particles>(e),
        ) else {
            continue;
        };
        if !s.enabled {
            continue;
        }
        let life = f64::from(s.lifetime_min.max(s.lifetime_max));
        longest = longest.max(life.min(st.run_time));
    }
    longest.min(limit)
}

/// The particle systems a view simulates and draws (on the GPU): each enabled system on an
/// active entity `shown`, its emitter's count of births and run time, and how its particles
/// move and look.
/// What the renderer keeps entity `e`'s state by, in the scene of `epoch` (see
/// [`FrameState::reset`]).
fn entity_key(e: Entity, epoch: u64) -> u64 {
    e.to_bits().get() ^ epoch.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// The particle systems' draws (`epoch`: the scene's, which their state is kept by).
pub fn particle_draws(
    scene: &Scene,
    pass: &WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    epoch: u64,
    shown: &dyn Fn(Entity) -> bool,
) -> Vec<umbara_render::ParticleDraw> {
    use umbara_render::{ParticleDraw, ParticleLook, ParticleSheet, ParticleSubEmitter};
    use umbara_scene::particles::{
        EmitShape, ParticleBlend, ParticleRender, ParticleSystem, Particles, SheetMode, SubEmitOn,
    };
    let mut out = Vec::new();
    for e in scene.pass_with::<ParticleSystem>(pass) {
        let (Some(s), Some(st)) = (
            scene.get_ref::<ParticleSystem>(e),
            scene.get_ref::<Particles>(e),
        ) else {
            continue;
        };
        if !s.enabled || !shown(e) {
            continue;
        }
        let world = scene.global_matrix(e);
        let pull = st.gravity * s.gravity;
        let gravity = if s.world_space {
            pull
        } else {
            // In its own space, gravity is turned and scaled as the system is.
            world.inverse().transform_vector3(pull)
        };
        let mut colors = [[0.0f32; 4]; 16];
        let mut sizes = [0.0f32; 16];
        let k = s.intensity.max(0.0);
        for i in 0..16 {
            let t = i as f32 / 15.0;
            let (c, a) = s.color_at(t);
            let raw = if k > 0.0 {
                umbara_scene::components::Color::rgb(c.r / k, c.g / k, c.b / k)
            } else {
                c
            };
            let lin = linear(raw) * k;
            colors[i] = [lin.x, lin.y, lin.z, a];
            sizes[i] = s.size_at(t).max(0.0);
        }
        let look = match s.render {
            ParticleRender::Billboard => ParticleLook::Billboard,
            ParticleRender::Stretched => ParticleLook::Stretched(s.stretch.max(0.0)),
            ParticleRender::Mesh => match cache.mesh(src, &s.mesh.0) {
                Some(m) => ParticleLook::Mesh(s.mesh.0.clone(), m),
                None => ParticleLook::Billboard,
            },
        };
        let sub_emitter = s
            .sub_emitter
            .enabled
            .then(|| umbara_scene::particles::sub_emitter_of(scene, e))
            .flatten()
            .map(|c| ParticleSubEmitter {
                target: entity_key(c, epoch),
                count: s.sub_emitter.count,
                on_collision: s.sub_emitter.on == SubEmitOn::Collision,
            });
        out.push(ParticleDraw {
            emissions: st
                .emissions
                .iter()
                .map(|m| umbara_render::ParticleEmission {
                    time: m.time,
                    first: m.first,
                    count: m.count,
                    position: m.params.position,
                    velocity: m.params.velocity,
                    color: m.params.color.map(|(c, a)| linear(c).extend(a).to_array()),
                    size: m.params.size,
                    lifetime: m.params.lifetime,
                })
                .collect(),
            id: entity_key(e, epoch),
            world,
            max: s.max_particles.max(1),
            born: st.born,
            time: st.run_time,
            generation: st.generation,
            seed: st.seed,
            world_space: s.world_space,
            shape: match s.shape {
                EmitShape::Point => 0,
                EmitShape::Sphere => 1,
                EmitShape::Hemisphere => 2,
                EmitShape::Cone => 3,
                EmitShape::Box => 4,
            },
            radius: s.radius.max(0.0),
            angle: s.angle.clamp(0.0, 89.0).to_radians(),
            box_size: s.box_size,
            lifetime: [s.lifetime_min, s.lifetime_max],
            speed: [s.speed_min, s.speed_max],
            size: [s.size_min, s.size_max],
            spin: [s.spin_min.to_radians(), s.spin_max.to_radians()],
            gravity,
            drag: s.drag.max(0.0),
            colors,
            sizes,
            noise: s.noise.enabled.then_some([
                s.noise.strength,
                s.noise.frequency,
                s.noise.scroll_speed,
            ]),
            collision: s
                .collision
                .enabled
                .then_some(umbara_render::ParticleCollision {
                    bounce: s.collision.bounce.clamp(0.0, 1.0),
                    keep: (1.0 - s.collision.dampen).clamp(0.0, 1.0),
                    lifetime_loss: s.collision.lifetime_loss.clamp(0.0, 1.0),
                    kill: s.collision.kill,
                }),
            sheet: s.texture_sheet.enabled.then_some(ParticleSheet {
                columns: s.texture_sheet.columns.max(1),
                rows: s.texture_sheet.rows.max(1),
                fps: (s.texture_sheet.mode == SheetMode::Fps).then_some(s.texture_sheet.fps),
                random_start: s.texture_sheet.random_start,
            }),
            trail: s.trails.enabled.then_some((
                s.trails.points.clamp(2, 32),
                s.trails.length.max(0.01),
                s.trails.width.max(0.0),
            )),
            sub_emitter,
            look,
            additive: s.blend == ParticleBlend::Additive,
            texture: texture(src, cache, &s.texture.0),
        });
    }
    out
}

/// A script's value as the property `kind` takes it; `None` if it can't be.
fn property_value(
    kind: &umbara_assets::shader::PropertyKind,
    v: &umbara_scene::ShaderValue,
) -> Option<PropertyValue> {
    use umbara_assets::shader::PropertyKind as K;
    use umbara_scene::ShaderValue as V;
    Some(match (kind, v) {
        (K::Float | K::Range(..), V::Number(n)) => PropertyValue::Float(*n),
        (K::Int, V::Number(n)) => PropertyValue::Int(n.round() as i32),
        (K::Toggle, V::Number(n)) => PropertyValue::Bool(*n != 0.0),
        (K::Enum(names), V::Number(n)) => {
            PropertyValue::Choice(names.get(n.max(0.0) as usize)?.clone())
        }
        (K::Color { .. }, V::Color(c) | V::Vector(c)) => PropertyValue::Color(*c),
        (K::Vector, V::Vector(c) | V::Color(c)) => PropertyValue::Vector(*c),
        (K::Texture(_), V::Texture(t)) => PropertyValue::Texture(t.clone()),
        _ => return None,
    })
}

/// A mesh renderer's material with what scripts changed: the shaders' global values for
/// properties the material doesn't set, then the renderer's own values over all; and the
/// globals it took.
fn changed_material(
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    mr: &umbara_scene::components::MeshRenderer,
    globals: &Globals,
    own: &Globals,
) -> (Arc<Material>, GlobalsRead) {
    let mut read = GlobalsRead::default();
    let mut data = cache
        .material(src, &mr.material.0)
        .map(|m| (*m).clone())
        .unwrap_or_default();
    if !mr.texture.0.is_empty() {
        data.set("base_map", PropertyValue::Texture(mr.texture.0.clone()));
    }
    if let Ok(decl) = cache.shader(src, &data.shader) {
        for (name, v) in globals {
            if !data.properties.contains_key(name)
                && let Some(p) = decl.property(name)
                && let Some(pv) = property_value(&p.kind, v)
            {
                data.set(name, pv);
                read.took.push((name.clone(), v.clone()));
            } else {
                read.ignored.push(name.clone());
            }
        }
        for (name, v) in own {
            if let Some(p) = decl.property(name)
                && let Some(v) = property_value(&p.kind, v)
            {
                data.set(name, v);
            }
        }
    } else {
        read.ignored = globals.keys().cloned().collect();
    }
    let m = material(src, cache, state, &data);
    if m.custom
        .as_ref()
        .is_some_and(|c| c.shader.stage == Stage::Post)
    {
        return (error_material(), read);
    }
    (m, read)
}

/// A mesh renderer's material (`r`, with `texture` over its main one when set) as the
/// renderer takes it: resolved once, again when the asset cache changes.
fn resolved_material(
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    r: &str,
    texture: &str,
) -> Arc<Material> {
    if state.resolved_generation != cache.file_generation() {
        state.resolved.clear();
        state.resolved_generation = cache.file_generation();
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (r, texture).hash(&mut h);
    let key = h.finish();
    if let Some(list) = state.resolved.get_mut(&key) {
        // Made from generated assets changed since: resolved again.
        list.retain(|(a, b, _, read)| !(a == r && b == texture) || read.holds());
        if let Some((_, _, m, read)) = list.iter().find(|(a, b, _, _)| a == r && b == texture) {
            for name in &read.0 {
                cache.read_generated(name);
            }
            return m.clone();
        }
    }
    let watch = cache.watch_generated();
    let mut data = cache
        .material(src, r)
        .map(|m| (*m).clone())
        .unwrap_or_default();
    if !texture.is_empty() {
        // The renderer's texture over the material's main one.
        data.set("base_map", PropertyValue::Texture(texture.to_owned()));
    }
    let mut m = material(src, cache, state, &data);
    // A post-processing shader doesn't draw meshes.
    if m.custom
        .as_ref()
        .is_some_and(|c| c.shader.stage == Stage::Post)
    {
        m = error_material();
    }
    let read = GeneratedRead::of(cache.watched(watch));
    // Resolving it read assets: what was resolved before may have changed.
    if state.resolved_generation != cache.file_generation() {
        state.resolved.clear();
        state.resolved_generation = cache.file_generation();
    }
    state.resolved.entry(key).or_default().push((
        r.to_owned(),
        texture.to_owned(),
        m.clone(),
        read,
    ));
    m
}

/// Entity `e`'s `mesh` as it's deformed: mixed by its Blend Shapes, or played by its Vertex
/// Cache (on the CPU, again only when they change); and which (`"morph"`, `"cache"`), `None`
/// as it is.
fn deformed_mesh(
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    e: Entity,
    mesh: &Arc<MeshData>,
) -> (Arc<MeshData>, Option<&'static str>) {
    let mut out = (mesh.clone(), None);
    if mesh.has_morphs()
        && let Some(b) = scene.get_ref::<umbara_scene::components::BlendShapes>(e)
        && b.weights.iter().any(|w| w.abs() > 1e-5)
    {
        let fresh = state
            .morphed
            .get(&e)
            .is_some_and(|(base, w, _)| Arc::ptr_eq(base, mesh) && *w == b.weights);
        if !fresh {
            // The last mix's mesh refilled (copied only if it's still drawn elsewhere).
            state.morph_joints.remove(&e);
            let mut mixed = state
                .morphed
                .remove(&e)
                .map_or_else(MeshData::default, |(_, _, m)| {
                    Arc::try_unwrap(m).unwrap_or_else(|m| (*m).clone())
                });
            mesh.morph_into(&b.weights, &mut mixed);
            state
                .morphed
                .insert(e, (mesh.clone(), b.weights.clone(), Arc::new(mixed)));
        }
        if let Some((_, _, m)) = state.morphed.get(&e) {
            out = (m.clone(), Some("morph"));
        }
    }
    // Cloth: drawn where physics has it.
    if let Some(pose) = scene
        .get_ref::<umbara_scene::deform::ClothPose>(e)
        .filter(|p| p.positions.len() == out.0.positions.len())
    {
        let base = out.0;
        let key: CacheKey = (Arc::as_ptr(&base) as usize, 0, 0, pose.revision as usize, 0);
        if state.cached.get(&e).is_none_or(|(k, _)| *k != key) {
            let mut posed = state
                .cached
                .remove(&e)
                .map_or_else(MeshData::default, |(_, m)| {
                    Arc::try_unwrap(m).unwrap_or_else(|m| (*m).clone())
                });
            if posed.positions.len() != base.positions.len()
                || posed.indices.len() != base.indices.len()
            {
                let revision = posed.revision;
                posed = (*base).clone();
                posed.morphs.clear();
                posed.revision = revision;
            }
            posed.positions.copy_from_slice(&pose.positions);
            if posed.normals.len() == pose.normals.len() {
                posed.normals.copy_from_slice(&pose.normals);
            }
            let (lo, hi) = posed.positions.iter().fold(
                (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                |(lo, hi), p| (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p))),
            );
            if !posed.positions.is_empty() {
                posed.min = lo;
                posed.max = hi;
            }
            posed.revision += 1;
            state.cached.insert(e, (key, Arc::new(posed)));
        }
        return match state.cached.get(&e) {
            Some((_, m)) => (m.clone(), Some("cloth")),
            None => (base, out.1),
        };
    }
    let Some(vc) = scene
        .get_ref::<umbara_scene::deform::VertexCache>(e)
        .filter(|v| v.enabled && !v.cache.is_none())
        .map(|v| (*v).clone())
    else {
        return out;
    };
    let Some(data) = vertex_cache_data(src, cache, state, vc.cache.guid()) else {
        return out;
    };
    let start = *state.cache_clocks.entry(e).or_insert(state.time);
    let played = if vc.play {
        (state.time - start) * vc.speed
    } else {
        0.0
    };
    let at = data.at((vc.time + played) * vc.frame_rate.max(1e-3), vc.looping);
    let base = out.0;
    let key: CacheKey = (
        Arc::as_ptr(&base) as usize,
        Arc::as_ptr(&data) as usize,
        at.0,
        at.1,
        at.2.to_bits(),
    );
    if state.cached.get(&e).is_none_or(|(k, _)| *k != key) {
        if state.cache_maps.len() > 256 {
            state.cache_maps.clear();
        }
        let map = state
            .cache_maps
            .entry((key.0, key.1))
            .or_insert_with(|| {
                let map = Arc::new(data.map_to(&base.positions));
                (base.clone(), data.clone(), map)
            })
            .2
            .clone();
        let mut posed = state
            .cached
            .remove(&e)
            .map_or_else(MeshData::default, |(_, m)| {
                Arc::try_unwrap(m).unwrap_or_else(|m| (*m).clone())
            });
        data.pose_into(&base, &map, at, &mut posed);
        state.cached.insert(e, (key, Arc::new(posed)));
    }
    match state.cached.get(&e) {
        Some((_, m)) => (m.clone(), Some("cache")),
        None => (base, out.1),
    }
}

/// Vertex cache `guid`'s data, read once (again when the project's files change).
fn vertex_cache_data(
    src: &dyn AssetSource,
    cache: &AssetCache,
    state: &mut FrameState,
    guid: &str,
) -> Option<Arc<umbara_assets::vertex_cache::VertexCacheData>> {
    if state.caches_generation != cache.file_generation() {
        state.vertex_caches.clear();
        state.caches_generation = cache.file_generation();
    }
    state
        .vertex_caches
        .entry(guid.to_owned())
        .or_insert_with(|| {
            src.load_vertex_cache(guid)
                .ok()
                .and_then(|b| umbara_assets::vertex_cache::VertexCacheData::from_pc2(&b).ok())
                .map(Arc::new)
        })
        .clone()
}

/// The world as it's drawn: every entity where its Transform puts it, and those on a Surface
/// Attachment where their surface carries them (their children with them).
pub fn world_pass(
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
) -> WorldPass {
    let mut pass = scene.world_pass();
    attach(scene, &mut pass, src, cache, state);
    pass
}

/// Surface Attachments: each carried entity where its point of its target's surface is now,
/// turned as the surface there is. The point is found the first time (and when the entity's
/// Transform, the target or its mesh changes): the nearest on the surface as it is then.
fn attach(
    scene: &Scene,
    pass: &mut WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
) {
    use umbara_scene::deform::SurfaceAttachment;
    let carried = scene.active_with::<SurfaceAttachment>();
    if carried.is_empty() {
        state.attachments.clear();
        return;
    }
    let mut seen = EntitySet::default();
    for e in carried {
        let Some(a) = scene.get::<SurfaceAttachment>(e).filter(|a| a.enabled) else {
            continue;
        };
        let Some(target) = scene.entity(a.target).filter(|&t| t != e) else {
            continue;
        };
        let Some(mr) = scene
            .get_ref::<MeshRenderer>(target)
            .map(|m| m.mesh.0.clone())
        else {
            continue;
        };
        let Some(base) = cache.mesh(src, &mr) else {
            continue;
        };
        let (mesh, _) = deformed_mesh(scene, src, cache, state, target, &base);
        let skin = if mesh.is_skinned() {
            skinning(scene, pass, src, cache, state, target, &mesh)
        } else {
            None
        };
        let world = pass.matrix(target);
        // A vertex where the surface has it now, in the world.
        let point = |v: usize| -> Vec3 {
            let p = Vec3::from(mesh.positions.get(v).copied().unwrap_or_default());
            let p = match (&skin, mesh.joints.get(v), mesh.weights.get(v)) {
                (Some(s), Some(j), Some(w)) => {
                    let mut m = Mat4::ZERO;
                    let mut total = 0.0;
                    for k in 0..4 {
                        if let Some(b) = s.bones.get(usize::from(j[k])).filter(|_| w[k] > 0.0) {
                            m += *b * w[k];
                            total += w[k];
                        }
                    }
                    if total > 0.0 {
                        (m * (1.0 / total)).transform_point3(p)
                    } else {
                        p
                    }
                }
                _ => p,
            };
            world.transform_point3(p)
        };
        let corners = |t: usize| -> Option<[Vec3; 3]> {
            let i = mesh.indices.get(t * 3..t * 3 + 3)?;
            Some([
                point(i[0] as usize),
                point(i[1] as usize),
                point(i[2] as usize),
            ])
        };
        let local = scene.transform(e);
        let held = state
            .attachments
            .get(&e)
            .is_some_and(|h| h.target == target && h.local == local && Arc::ptr_eq(&h.mesh, &base));
        if !held {
            // The nearest point of the surface as it is now.
            let at = pass.matrix(e).w_axis.truncate();
            let mut best: Option<(f32, usize, Vec3)> = None;
            for t in 0..mesh.indices.len() / 3 {
                let Some(c) = corners(t) else {
                    continue;
                };
                let (q, bary) = nearest_on_triangle(at, c);
                let d = q.distance_squared(at);
                if best.is_none_or(|(b, _, _)| d < b) {
                    best = Some((d, t, bary));
                }
            }
            let Some((_, triangle, barycentric)) = best else {
                continue;
            };
            let Some(c) = corners(triangle) else {
                continue;
            };
            let offset = triangle_frame(c, barycentric).inverse() * pass.matrix(e);
            state.attachments.insert(
                e,
                Attachment {
                    target,
                    local,
                    mesh: base.clone(),
                    triangle,
                    barycentric,
                    offset,
                },
            );
        }
        let Some(h) = state.attachments.get(&e) else {
            continue;
        };
        if let Some(c) = corners(h.triangle) {
            let m = triangle_frame(c, h.barycentric) * h.offset;
            pass.set_matrix(scene, e, m);
        }
        seen.insert(e);
    }
    state.attachments.retain(|e, _| seen.contains(e));
}

/// A point of a triangle's surface and its turn: at its barycentric point `b`, x along its
/// first edge, z its normal.
fn triangle_frame([a, b0, c]: [Vec3; 3], b: Vec3) -> Mat4 {
    let origin = a * b.x + b0 * b.y + c * b.z;
    let x = (b0 - a).normalize_or(Vec3::X);
    let z = (b0 - a).cross(c - a).normalize_or(Vec3::Z);
    let y = z.cross(x).normalize_or(Vec3::Y);
    Mat4::from_cols(
        x.extend(0.0),
        y.extend(0.0),
        z.extend(0.0),
        origin.extend(1.0),
    )
}

/// The point of triangle `abc` nearest `p`, and its barycentric coordinates (Ericson's).
fn nearest_on_triangle(p: Vec3, [a, b, c]: [Vec3; 3]) -> (Vec3, Vec3) {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, Vec3::X);
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, Vec3::Y);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, Vec3::new(1.0 - v, v, 0.0));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, Vec3::Z);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, Vec3::new(1.0 - w, 0.0, w));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, Vec3::new(0.0, 1.0 - w, w));
    }
    let denom = 1.0 / (va + vb + vc).max(1e-20);
    let (v, w) = (vb * denom, vc * denom);
    (a + ab * v + ac * w, Vec3::new(1.0 - v - w, v, w))
}

/// Entity `e`'s skinned `mesh` as its Skin's bones pose it, now and last frame (`None`
/// without a Skin, or while its skeleton isn't loaded: the mesh as it was bound).
fn skinning(
    scene: &Scene,
    pass: &WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    e: Entity,
    mesh: &Arc<MeshData>,
) -> Option<Arc<Skinning>> {
    let skin = scene.get_ref::<umbara_scene::components::Skin>(e)?;
    if !skin.enabled {
        return None;
    }
    let (guid, part) = skin.skin.0.split_once('#')?;
    let index: usize = part.strip_prefix('s')?.parse().ok()?;
    let model = cache.model_for_drawing(src, guid)?;
    let bind = model.skins.get(index)?;
    let mut root = e;
    for _ in 0..skin.root_up {
        root = scene.parent(root)?;
    }
    // Its bones' entities: found by path again only when the hierarchy or the paths change.
    let structure = scene.structure();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    skin.bones.hash(&mut h);
    let paths = h.finish();
    let found = state
        .bone_paths
        .get(&e)
        .is_some_and(|b| b.structure == structure && b.root == root && b.paths == paths);
    if !found {
        let bones = skin
            .bones
            .iter()
            .map(|p| umbara_scene::animation::find_path(scene, root, p))
            .collect();
        state.bone_paths.insert(
            e,
            BonePaths {
                structure,
                root,
                paths,
                bones,
            },
        );
    }
    let to_mesh = pass.matrix(e).inverse();
    let bones: Vec<Mat4> = state
        .bone_paths
        .get(&e)?
        .bones
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let bone = b.map_or(Mat4::IDENTITY, |b| pass.matrix(b));
            let inverse_bind = bind.inverse_bind.get(i).copied().unwrap_or(Mat4::IDENTITY);
            to_mesh * bone * inverse_bind
        })
        .collect();
    let prev = state
        .last_bones
        .get(&e)
        .filter(|p| p.len() == bones.len())
        .cloned()
        .unwrap_or_else(|| bones.clone());
    let mixed = state
        .morphed
        .get(&e)
        .is_some_and(|(_, _, m)| Arc::ptr_eq(m, mesh));
    let joints = if mixed {
        match state.morph_joints.get(&e) {
            Some((m, j)) if Arc::ptr_eq(m, mesh) => j.clone(),
            _ => {
                let j = Arc::new(mesh.joint_bounds());
                state.morph_joints.insert(e, (mesh.clone(), j.clone()));
                j
            }
        }
    } else {
        if state.joint_bounds.len() > 1024 {
            state.joint_bounds.clear();
        }
        state
            .joint_bounds
            .entry(Arc::as_ptr(mesh) as usize)
            .or_insert_with(|| (mesh.clone(), Arc::new(mesh.joint_bounds())))
            .1
            .clone()
    };
    let (min, max) = mesh.posed_bounds(&joints, &bones);
    Some(Arc::new(Skinning {
        bones,
        prev,
        min,
        max,
    }))
}

/// The path of a model's node from the model's top (names, `/`-separated), as entities placed
/// from the model are named. A node with an earlier sibling of the same name is named with
/// which one it is (`Box#1` the second `Box`), as [`umbara_scene::animation::find_path`]
/// finds it: each one's tracks move its own entity.
pub fn node_path(model: &umbara_assets::ModelData, node: usize) -> String {
    let mut parent = vec![None; model.nodes.len()];
    for (i, n) in model.nodes.iter().enumerate() {
        for &c in &n.children {
            if let Some(p) = parent.get_mut(c) {
                *p = Some(i);
            }
        }
    }
    let mut names = Vec::new();
    let mut at = Some(node);
    let mut guard = 0;
    while let Some(i) = at {
        let Some(n) = model.nodes.get(i) else {
            break;
        };
        let siblings = match parent[i] {
            Some(p) => model
                .nodes
                .get(p)
                .map_or(&[][..], |p| p.children.as_slice()),
            None => model.roots.as_slice(),
        };
        let before = siblings
            .iter()
            .take_while(|&&s| s != i)
            .filter(|&&s| model.nodes.get(s).is_some_and(|s| s.name == n.name))
            .count();
        names.push(if before == 0 {
            n.name.clone()
        } else {
            format!("{}#{before}", n.name)
        });
        at = parent[i];
        guard += 1;
        if guard > model.nodes.len() {
            break;
        }
    }
    names.reverse();
    names.join("/")
}

/// Animation `index` of a model as a clip for an Animation on the model's top entity.
pub fn model_clip(
    model: &umbara_assets::ModelData,
    index: usize,
) -> Option<umbara_scene::animation::AnimationClip> {
    use umbara_assets::ChannelProperty as P;
    use umbara_scene::animation::{
        AnimationClip, AnimationTrack, Interpolation, KeyValue, Keyframe,
    };
    let anim = model.animations.get(index)?;
    // Morph weights: a track per target, on the node's mesh entity (its children, one per
    // mesh, when it has several).
    let mut weights = Vec::new();
    for c in &anim.channels {
        let P::Weight(t) = c.property else {
            continue;
        };
        let keys: Vec<Keyframe> = c
            .times
            .iter()
            .zip(&c.values)
            .map(|(&time, v)| Keyframe {
                time,
                value: KeyValue::Number(v[0]),
                interpolation: if c.step {
                    Interpolation::Step
                } else {
                    Interpolation::Linear
                },
            })
            .collect();
        let path = node_path(model, c.node);
        let meshes = model
            .nodes
            .get(c.node)
            .map_or(&[][..], |n| n.meshes.as_slice());
        let paths: Vec<String> = match meshes {
            [_] | [] => vec![path],
            many => many
                .iter()
                .filter_map(|&m| model.meshes.get(m))
                .map(|m| format!("{path}/{}", m.name))
                .collect(),
        };
        for p in paths {
            weights.push(AnimationTrack {
                path: p,
                property: format!("Blend Shapes.weights[{t}]"),
                keys: keys.clone(),
            });
        }
    }
    let tracks = anim
        .channels
        .iter()
        .filter(|c| !matches!(c.property, P::Weight(_)))
        .map(|c| {
            let property = match c.property {
                P::Translation => "Transform.position",
                P::Rotation => "Transform.rotation",
                _ => "Transform.scale",
            };
            let keys = c
                .times
                .iter()
                .zip(&c.values)
                .map(|(&time, v)| Keyframe {
                    time,
                    value: match c.property {
                        P::Rotation => KeyValue::Rotation(Quat::from_array(*v).normalize()),
                        _ => KeyValue::Vector(Vec3::new(v[0], v[1], v[2])),
                    },
                    interpolation: if c.step {
                        Interpolation::Step
                    } else {
                        Interpolation::Linear
                    },
                })
                .collect();
            AnimationTrack {
                path: node_path(model, c.node),
                property: property.to_owned(),
                keys,
            }
        })
        .chain(weights)
        .collect();
    // The rest pose of the bones it moves, for playing it on other skeletons.
    let mut nodes: Vec<usize> = anim.channels.iter().map(|c| c.node).collect();
    nodes.sort_unstable();
    nodes.dedup();
    let rest = nodes
        .into_iter()
        .filter_map(|n| {
            let node = model.nodes.get(n)?;
            Some(umbara_scene::animation::RestPose {
                path: node_path(model, n),
                position: node.position,
                rotation: node.rotation,
            })
        })
        .collect();
    Some(AnimationClip {
        tracks,
        rest,
        events: Vec::new(),
    })
}

/// A frame's LOD groups (those on, on active entities): how big each is and where, the same
/// for every camera, and where each entity's object is.
struct Lods {
    groups: Vec<LodShape>,
    /// Each object's index, by its entity.
    index: EntityMap<usize>,
}

struct LodShape {
    entity: Entity,
    lod: LodGroup,
    /// Its size (LOD 0's biggest mesh across) and centre, in the world.
    size: f32,
    center: Vec3,
}

/// Each LOD group's levels, by group: the entities under each of its children. Found again
/// when the scene's hierarchy changes.
#[derive(Default)]
struct LodLevels {
    structure: u64,
    levels: EntityMap<Vec<Vec<Entity>>>,
}

fn lod_shapes(scene: &Scene, pass: &WorldPass, objects: &[Object], state: &mut FrameState) -> Lods {
    let groups: Vec<(Entity, LodGroup)> = scene
        .world()
        .query::<(Entity, &LodGroup)>()
        .iter()
        .filter(|(e, l)| l.enabled && pass.active(*e))
        .map(|(e, l)| (e, *l))
        .collect();
    if groups.is_empty() {
        return Lods {
            groups: Vec::new(),
            index: EntityMap::default(),
        };
    }
    if state.lod_levels.structure != scene.structure() {
        state.lod_levels = LodLevels {
            structure: scene.structure(),
            levels: EntityMap::default(),
        };
    }
    // Each entity's object, found at once (a scan of every object per group was quadratic:
    // 37 ms a frame for a thousand trees).
    let index: EntityMap<usize> = objects
        .iter()
        .enumerate()
        .map(|(i, o)| (o.entity, i))
        .collect();
    let mut shapes = Vec::with_capacity(groups.len());
    for (e, lod) in groups {
        let levels = state.lod_levels.levels.entry(e).or_insert_with(|| {
            scene
                .children(e)
                .into_iter()
                .map(|c| scene.subtree(c))
                .collect()
        });
        let Some(lod0) = levels.first() else {
            continue;
        };
        // The group's size: LOD 0's biggest mesh.
        let mut size = 0.0f32;
        let mut center = pass.matrix(e).transform_point3(Vec3::ZERO);
        for o in lod0
            .iter()
            .filter_map(|d| index.get(d))
            .filter_map(|&i| objects.get(i))
        {
            let m = &o.item.model;
            let scale = m
                .x_axis
                .truncate()
                .length()
                .max(m.y_axis.truncate().length())
                .max(m.z_axis.truncate().length());
            let (lo, hi) = o.item.bounds();
            let r = (hi - lo).length() * 0.5 * scale;
            if r * 2.0 > size {
                size = r * 2.0;
                center = m.transform_point3((lo + hi) * 0.5);
            }
        }
        shapes.push(LodShape {
            entity: e,
            lod,
            size,
            center,
        });
    }
    Lods {
        groups: shapes,
        index,
    }
}

/// The objects (by index) LOD groups hide from a camera at `eye` (vertical field of view
/// `fov` radians, or orthographic with half-height `ortho`).
fn lod_hidden(
    lods: &Lods,
    levels: &LodLevels,
    count: usize,
    eye: Vec3,
    fov: f32,
    ortho: Option<f32>,
) -> Vec<bool> {
    let mut hidden = vec![false; count];
    for g in &lods.groups {
        let Some(lv) = levels.levels.get(&g.entity) else {
            continue;
        };
        let height = match ortho {
            Some(h) => g.size / (2.0 * h.max(1e-3)),
            None => {
                g.size / (2.0 * (g.center - eye).length().max(1e-3) * (fov * 0.5).tan().max(1e-3))
            }
        };
        // Past the last level there is: the last.
        let level = g
            .lod
            .level(height)
            .map(|l| l.min(lv.len().saturating_sub(1)));
        for (i, sub) in lv.iter().enumerate() {
            if level == Some(i) {
                continue;
            }
            for d in sub {
                if let Some(h) = lods.index.get(d).and_then(|&k| hidden.get_mut(k)) {
                    *h = true;
                }
            }
        }
    }
    hidden
}

/// The frame's cameras, in drawing order: render textures first, then the screen's by
/// depth. Empty when the scene has none.
pub fn cameras(
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    graphics: &GraphicsSettings,
    input: FrameInput,
    hidden: &dyn Fn(Entity) -> bool,
) -> Vec<CameraDraw> {
    let _s = umbara_assets::profile::scope("Render: Build Frame");
    let mut pass = {
        let _s = umbara_assets::profile::scope("Frame: World Pass");
        scene.world_pass()
    };
    let mut cams: Vec<(Entity, Camera)> = scene
        .pass_with::<Camera>(&pass)
        .into_iter()
        .filter_map(|e| {
            let c = scene.get::<Camera>(e)?;
            c.enabled.then_some((e, c))
        })
        .collect();
    if cams.is_empty() {
        return Vec::new();
    }
    cams.sort_by(|a, b| a.1.depth.total_cmp(&b.1.depth));
    state.time += input.dt;
    // What rides on surfaces, where they are this frame.
    attach(scene, &mut pass, src, cache, state);
    let objects = {
        let _s = umbara_assets::profile::scope("Frame: Objects");
        objects(scene, &pass, src, cache, state, hidden)
    };
    let lods = {
        let _s = umbara_assets::profile::scope("Frame: LOD Groups");
        lod_shapes(scene, &pass, &objects, state)
    };
    let environment = environment(&scene.settings.lighting, sun_in(scene, &pass), src, cache);
    let (lights, cookies) = lights_and_cookies(scene, &pass, graphics.shadow_filtering, src, cache);
    let wind = wind_in(scene, &pass, state.time);
    let _s = umbara_assets::profile::scope("Frame: Cameras");
    let probes = if graphics.reflection_probes {
        probes_in(scene, &pass, src, cache, state)
    } else {
        Vec::new()
    };
    let quality = quality(graphics);
    // Taken out while the cameras are drawn (they need the state too).
    let occlusion = {
        let _s = umbara_assets::profile::scope("Frame: Occlusion Culling");
        read_occlusion(scene, src, state);
        state.occlusion.take()
    };
    state.occlusion_culled = 0;
    // A realtime probe due a capture (the renderer captures it from what the camera's given):
    // no camera leaves anything out this frame.
    let probe_due = probes.iter().any(|p| {
        p.realtime
            .is_some_and(|n| state.probes_given.get(&p.key) != Some(&n))
    });
    let mut out = Vec::new();
    for (e, cam) in cams {
        let texture = scene.get::<CameraTarget>(e).and_then(|t| {
            cache
                .render_texture(src, &t.texture.0)
                .map(|d| (t.texture.0.clone(), d.size()))
        });
        let rect = if texture.is_some() {
            [0.0, 0.0, 1.0, 1.0]
        } else {
            umbara_scene::camera::viewport(&cam)
        };
        let size = texture
            .as_ref()
            .map_or([input.size[0] as f32, input.size[1] as f32], |(_, s)| {
                [s[0] as f32, s[1] as f32]
            });
        // The same view scripts convert the screen through.
        let Some(cv) = umbara_scene::camera::CameraView::new(&cam, pass.matrix(e), size, rect)
        else {
            continue;
        };
        let (eye, fov, ortho_h, orthographic) = (cv.eye, cv.fov, cv.ortho_height, cv.orthographic);
        let mut view = View::new(cv.view, cv.proj, cv.orthographic, cv.near, cv.far);
        view.clear = match cam.clear_flags {
            ClearFlags::Skybox => Clear::Sky,
            ClearFlags::SolidColor => Clear::Color(linear(cam.background)),
            ClearFlags::DepthOnly => Clear::DepthOnly,
            ClearFlags::Nothing => Clear::Nothing,
        };
        view.environment = environment.clone();
        view.lightmap = state.lightmap();
        // Realtime global illumination, traced with the first camera's view.
        view.realtime_gi = realtime_gi(scene, out.is_empty());
        view.lights = lights.clone();
        view.cookies = cookies.clone();
        view.wind = wind.clone();
        view.probes = probes.clone();
        let mut q = quality;
        (view.post, view.effects) = camera_look(
            scene,
            eye,
            cam.volume_mask,
            cam.post_processing,
            Some(cam.focus_distance),
            graphics,
            src,
            cache,
            state,
            &mut q,
        );
        q.anti_aliasing = anti_aliasing(cam.anti_aliasing);
        q.taa_history = cam.taa_history.clamp(0.5, 0.97);
        q.taa_clip = cam.taa_clip.clamp(0.5, 2.0);
        q.msaa = cam.msaa.samples();
        view.quality = q;
        view.dt = input.dt;
        view.time = state.time;
        let lod = {
            let _s = umbara_assets::profile::scope("Frame: LOD Levels");
            lod_hidden(
                &lods,
                &state.lod_levels,
                objects.len(),
                eye,
                fov,
                orthographic.then_some(ortho_h),
            )
        };
        let _s = umbara_assets::profile::scope("Frame: Draw Items");
        view.planar = planar_reflection(scene, &pass, cam.culling_mask, &view);
        // Realtime light probes, traced with the first camera's view.
        if out.is_empty() {
            view.gi = gi_requests(scene, &pass);
        }
        // What the view can't show (out of its frustum, casting no shadow it shows) left out,
        // unless something draws or traces the scene from elsewhere with what it's given: a
        // mirror, realtime GI or light probes, reflections or the sun's shadows traced through
        // the scene, a probe's capture.
        let everything = probe_due
            || view.planar.is_some()
            || view.realtime_gi.is_some()
            || !view.gi.is_empty()
            || (view.quality.ssr
                && view.quality.ray_tracing
                && view.post.ssr_ray_traced
                && view.post.ssr_intensity > 0.0)
            || (view.quality.ray_tracing && view.quality.ray_traced_shadows);
        let reach = (!everything).then(|| umbara_render::Reach::of(&view));
        let shown = |it: &DrawItem, shadow_only: bool| {
            reach.as_ref().is_none_or(|r| r.keeps(it, shadow_only))
        };
        let sees = |o: &Object| cam.culling_mask & (1u32 << (o.layer & 31)) != 0;
        // What the baked occlusion culling sees from the camera's cell (none outside it).
        let seen = occlusion
            .as_ref()
            .filter(|_| cam.occlusion_culling)
            .and_then(|o| Some((o, o.data.as_ref()?.seen_from(eye)?)));
        let culled = |o: &Object| {
            let Some((occ, set)) = seen else {
                return false;
            };
            let hidden = |e: &Entity| {
                occ.bits
                    .get(e)
                    .is_some_and(|&b| !umbara_assets::occlusion::seen(set, b as usize))
            };
            match o.batch {
                Some(i) => state
                    .batches
                    .batches
                    .get(i)
                    .is_some_and(|(_, _, members)| members.iter().all(hidden)),
                None => hidden(&o.entity),
            }
        };
        let mut items: Vec<DrawItem> = Vec::with_capacity(objects.len());
        let mut resident: Vec<DrawItem> = Vec::new();
        let mut left_out = 0;
        for (o, hid) in objects.iter().zip(&lod) {
            if !sees(o) || *hid {
                continue;
            }
            if culled(o) {
                left_out += 1;
                // Its shadow may still fall where the camera sees.
                if o.item.cast_shadows && shown(&o.item, true) {
                    let mut it = o.item.clone();
                    it.shadow_only = true;
                    items.push(it);
                } else {
                    resident.push(o.item.clone());
                }
                continue;
            }
            if shown(&o.item, o.item.shadow_only) {
                items.push(o.item.clone());
            } else {
                resident.push(o.item.clone());
            }
        }
        state.occlusion_culled += left_out;
        // Lines and trails this camera sees, facing it.
        items.extend(ribbon_draws(scene, &pass, src, cache, state, eye, &|p| {
            cam.culling_mask & (1u32 << (scene.layer(p) & 31)) != 0
        }));
        // Decals this camera sees (by their layer), laid over what it draws.
        view.decals = decal_draws(scene, &pass, src, cache, &|p| {
            cam.culling_mask & (1u32 << (scene.layer(p) & 31)) != 0
        });
        // Particles this camera sees (by their layer).
        view.particles = particle_draws(scene, &pass, src, cache, state.epoch, &|p| {
            cam.culling_mask & (1u32 << (scene.layer(p) & 31)) != 0
        });
        rewind_particles(&mut view.particles, state.particles_back);
        out.push(CameraDraw {
            view,
            items,
            resident,
            rect,
            texture,
            entity: e,
        });
    }
    if probe_due {
        state.probes_given = probes
            .iter()
            .filter_map(|p| Some((p.key.clone(), p.realtime?)))
            .collect();
    }
    // Render textures first: screen cameras may show them.
    state.occlusion = occlusion;
    out.sort_by_key(|c| c.texture.is_none());
    cuts(&mut out, &mut state.last_cameras);
    // Kept, not made again: thousands of entries a frame, without growing a new map.
    state.prev.clear();
    state
        .prev
        .extend(objects.iter().map(|o| (o.entity, o.item.model)));
    out
}

/// What reflection probes bake: the scene lit as the game is, every mesh (no camera's
/// culling), seen from no camera in particular (the bake places it). The editor's Bake
/// Reflection Probes and `umbara-cli probes` bake from it.
pub fn bake_view(
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    graphics: &GraphicsSettings,
) -> (View, Vec<DrawItem>) {
    let mut view = View::new(Mat4::IDENTITY, Mat4::IDENTITY, false, 0.05, 1000.0);
    view.environment = environment(&scene.settings.lighting, sun(scene), src, cache);
    (view.lights, view.cookies) = lights_with_cookies(scene, graphics.shadow_filtering, src, cache);
    view.quality = quality(graphics);
    let mut state = FrameState::default();
    let mut items = free_view_items(
        scene,
        &scene.world_pass(),
        src,
        cache,
        &mut state,
        &|_| false,
        Vec3::ZERO,
        1.6,
        None,
    );
    // Without what light probes baked before give it: a bake is the same however many
    // came before it.
    for it in &mut items {
        it.light = None;
    }
    (view, items)
}

/// A light probe's light at a point, baked from what a view and its items show (as
/// [`umbara_render::Renderer::bake_light_probe`]).
pub type ProbeBake<'a> =
    dyn FnMut(&View, &[DrawItem], Vec3) -> Option<[f32; umbara_render::light_probes::SH]> + 'a;

/// The scene's light probe groups in `groups` baked (Lighting > Bake Light Probes) by
/// `probe` (a probe's light at a point, as [`umbara_render::Renderer::bake_light_probe`]),
/// from what `template` and `items` show ([`bake_view`]), as many times as the scene's light
/// probe bounces: each time after the first, what's inside a group lit by the bake before,
/// so light bounces once more. How many probes each bake baked, or the group a probe of
/// couldn't be read back.
pub fn bake_light_probes(
    scene: &mut Scene,
    groups: &[Entity],
    template: &View,
    items: &mut [DrawItem],
    probe: &mut ProbeBake<'_>,
) -> Result<usize, String> {
    use umbara_scene::components::{LightProbeGroup, PROBE_SH};
    let mut probes = 0;
    for bounce in 0..scene.settings.light_probes.bounces.max(1) {
        if bounce > 0 {
            light_from_baked_probes(scene, items);
        }
        let mut baked = Vec::new();
        probes = 0;
        for &e in groups {
            let Some(g) = scene.get_ref::<LightProbeGroup>(e) else {
                continue;
            };
            let m = scene.global_matrix(e);
            let grid = g.grid();
            let n = grid.iter().product::<u32>() as usize;
            let mut sh = Vec::with_capacity(n * PROBE_SH);
            for i in 0..n {
                let at = m.transform_point3(g.probe_position(i));
                let light = probe(template, items, at)
                    .ok_or_else(|| format!("{}: a probe couldn't be read back", scene.name(e)))?;
                sh.extend_from_slice(&light);
            }
            probes += n;
            baked.push((e, sh, grid));
        }
        // All at once: each group's bounce from the others' bake before, not this one's.
        for (e, sh, grid) in baked {
            if let Some(mut g) = scene.get::<LightProbeGroup>(e) {
                g.baked = sh;
                g.baked_grid = grid;
                scene.insert(e, g);
            }
        }
    }
    for it in items.iter_mut() {
        it.light = None;
    }
    Ok(probes)
}

/// Each of `items` inside a baked light probe group (enabled and active) lit by it, as a
/// game draws it (the first group it's in, by its centre); the rest by the sky.
fn light_from_baked_probes(scene: &Scene, items: &mut [DrawItem]) {
    use umbara_scene::components::{LightProbeGroup, LightProbeMode};
    let groups: Vec<(Mat4, _)> = scene
        .walk()
        .into_iter()
        .filter(|&e| scene.active_in_hierarchy(e))
        .filter_map(|e| {
            let g = scene
                .get_ref::<LightProbeGroup>(e)
                .filter(|g| g.enabled && g.mode == LightProbeMode::Baked && g.is_baked())?;
            Some((scene.global_matrix(e).inverse(), g))
        })
        .collect();
    for it in items {
        let (lo, hi) = it.bounds();
        let center = it.model.transform_point3((lo + hi) * 0.5);
        it.light = groups
            .iter()
            .find_map(|(inv, g)| g.sample(inv.transform_point3(center)))
            .map(Arc::new);
    }
}

/// What a free camera (the editor's Scene view) at `eye` sees: every layer, each LOD group's
/// level chosen for it (vertical field of view `fov` radians, or orthographic with
/// half-height `ortho`).
#[allow(clippy::too_many_arguments)]
pub fn free_view_items(
    scene: &Scene,
    pass: &WorldPass,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    state: &mut FrameState,
    hidden: &dyn Fn(Entity) -> bool,
    eye: Vec3,
    fov: f32,
    ortho: Option<f32>,
) -> Vec<DrawItem> {
    let objects = objects(scene, pass, src, cache, state, hidden);
    let lods = lod_shapes(scene, pass, &objects, state);
    let mut lod = lod_hidden(&lods, &state.lod_levels, objects.len(), eye, fov, ortho);
    // Previewing occlusion culling: what a camera here (or the camera picked) wouldn't see is
    // left out (shadows too); a camera picked also leaves out what's outside its frustum.
    if state.occlusion_preview {
        read_occlusion(scene, src, state);
        let (from, frustum) = match state.occlusion_camera {
            Some((at, vp)) => (at, Some(view_planes(vp))),
            None => (eye, None),
        };
        let mut culled = 0;
        let set = state.occlusion.as_ref().and_then(|o| {
            o.data
                .as_ref()
                .and_then(|d| d.seen_from(from))
                .map(|s| (o, s))
        });
        for (o2, hide) in objects.iter().zip(lod.iter_mut()) {
            if *hide {
                continue;
            }
            let occluded = set.is_some_and(|(o, set)| {
                o.bits
                    .get(&o2.entity)
                    .is_some_and(|&b| !umbara_assets::occlusion::seen(set, b as usize))
            });
            let outside = frustum.as_ref().is_some_and(|p| !item_in_view(p, &o2.item));
            if occluded || outside {
                *hide = true;
                culled += 1;
            }
        }
        state.occlusion_culled = culled;
    }
    // Kept, not made again: thousands of entries a frame, without growing a new map.
    state.prev.clear();
    state
        .prev
        .extend(objects.iter().map(|o| (o.entity, o.item.model)));
    let items: Vec<DrawItem> = objects
        .into_iter()
        .zip(lod)
        .filter(|(_, hid)| !hid)
        .map(|(o, _)| o.item)
        .collect();
    items
}

/// What a frame's cameras draw: the objects in their views (each camera's frustum: what's
/// outside it the renderer leaves out) and their triangles, and the objects drawn only for
/// their shadows (occlusion culling hid them, but their shadows may show).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewStats {
    pub draws: usize,
    pub triangles: usize,
    pub shadow_draws: usize,
}

/// [`ViewStats`] of the cameras a frame gathered ([`cameras`]).
pub fn view_stats<'a>(cams: impl IntoIterator<Item = &'a CameraDraw>) -> ViewStats {
    let mut st = ViewStats::default();
    for c in cams {
        let planes = view_planes(c.view.proj * c.view.view);
        for item in &c.items {
            if item.shadow_only {
                st.shadow_draws += 1;
            } else if item_in_view(&planes, item) {
                st.draws += 1;
                st.triangles += item.mesh.indices.len() / 3;
            }
        }
    }
    st
}

/// The six planes of a view's frustum (inside: dot >= 0), its depth from 0 to 1.
pub(crate) fn view_planes(vp: Mat4) -> [glam::Vec4; 6] {
    let r = [vp.row(0), vp.row(1), vp.row(2), vp.row(3)];
    [
        r[3] + r[0],
        r[3] - r[0],
        r[3] + r[1],
        r[3] - r[1],
        r[2],
        r[3] - r[2],
    ]
    .map(|p| p / p.truncate().length().max(1e-6))
}

/// Whether a draw item's bounding sphere is at least partly inside the planes.
pub(crate) fn item_in_view(planes: &[glam::Vec4; 6], item: &DrawItem) -> bool {
    let (lo, hi) = item.bounds();
    let centre = item.model.transform_point3((lo + hi) * 0.5);
    let (scale, _, _) = item.model.to_scale_rotation_translation();
    let radius = (hi - lo).length() * 0.5 * scale.abs().max_element();
    sphere_in_view(planes, centre, radius)
}

/// Whether a sphere is at least partly inside the planes.
fn sphere_in_view(planes: &[glam::Vec4; 6], centre: Vec3, radius: f32) -> bool {
    planes
        .iter()
        .all(|p| p.truncate().dot(centre) + p.w >= -radius)
}

/// What shows when no camera draws: black.
pub fn black_view() -> View {
    let mut view = View::new(Mat4::IDENTITY, Mat4::IDENTITY, false, 0.1, 1.0);
    view.clear = Clear::Color(Vec3::ZERO);
    view.quality = Quality {
        anti_aliasing: AntiAliasing::None,
        ambient_occlusion: AmbientOcclusion::Off,
        ssr: false,
        bloom: false,
        shadow_resolution: 0,
        ..Quality::default()
    };
    view
}

/// Draws a frame's cameras into `target`: their render textures first, then the screen's.
pub fn draw(
    renderer: &mut Renderer,
    target: &mut Target,
    state: &mut FrameState,
    cams: &[CameraDraw],
) {
    // The GPU's time for the whole frame: render textures and screen cameras.
    let _s = umbara_assets::profile::scope("Render: Submit");
    // The cameras' texture quality (the same for all: the game's), for the whole renderer.
    if let Some(c) = cams.first() {
        renderer.set_texture_quality(c.view.quality.texture_reduction);
    }
    renderer.begin_timing(target);
    draw_cameras(renderer, target, state, cams);
    renderer.end_timing(target);
    // What realtime light probes found, for the next frames' objects.
    if cams.iter().any(|c| !c.view.gi.is_empty()) {
        state.gi = renderer.gi_results();
    }
}

fn draw_cameras(
    renderer: &mut Renderer,
    target: &mut Target,
    state: &mut FrameState,
    cams: &[CameraDraw],
) {
    // What the cameras leave out kept ready: their meshes and materials stay on the GPU.
    for c in cams {
        renderer.keep_ready(&c.resident);
    }
    for c in cams {
        let Some((guid, size)) = &c.texture else {
            continue;
        };
        let slot = state.textures.entry(guid.clone()).or_default();
        renderer.fit(slot, *size);
        let Some(t) = slot.as_mut() else {
            continue;
        };
        renderer.render_camera(
            t,
            0,
            &c.view,
            &c.items,
            [0.0, 0.0, size[0] as f32, size[1] as f32],
        );
        renderer.bind_render_texture(&render_texture_key(guid), t);
    }
    let [w, h] = target.size;
    let mut drawn = false;
    for (i, c) in cams.iter().filter(|c| c.texture.is_none()).enumerate() {
        let r = c.rect;
        let viewport = [
            r[0] * w as f32,
            r[1] * h as f32,
            r[2] * w as f32,
            r[3] * h as f32,
        ];
        renderer.render_camera(target, i, &c.view, &c.items, viewport);
        drawn = true;
    }
    if !drawn {
        renderer.render(target, &black_view(), &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_scene::components::Transform;

    /// Realtime GI's mode reaches the renderer: probes by default, per pixel when asked.
    /// A scene change lets go of what the last scene's assets made: no mesh or material of
    /// it is kept alive for the rest of the session.
    #[test]
    fn a_scene_change_lets_go_of_the_last_ones_assets() {
        let mut state = FrameState::default();
        let mesh = Arc::new(MeshData::default());
        let material = Arc::new(Material::default());
        state.unwrapped.insert(
            1,
            (
                umbara_assets::identity::Same::of(&mesh),
                mesh.clone(),
                "m".into(),
            ),
        );
        state
            .tinted_ribbons
            .insert(2, (material.clone(), material.clone()));
        state.materials.insert(3, material.clone());
        state.reset();
        assert_eq!(Arc::strong_count(&mesh), 1);
        assert_eq!(Arc::strong_count(&material), 1);
    }

    #[test]
    fn realtime_gi_is_per_pixel_when_asked() {
        let mut scene = Scene::new("t");
        scene.settings.realtime_gi.enabled = true;
        assert!(realtime_gi(&scene, true).is_some_and(|g| !g.per_pixel));
        scene.settings.realtime_gi.mode = umbara_scene::settings::RealtimeGiMode::PerPixel;
        assert!(realtime_gi(&scene, true).is_some_and(|g| g.per_pixel));
    }

    /// Realtime GI fills its volumes' box (turned and scaled with them, several together),
    /// the scene's without one; a disabled or inactive volume doesn't count.
    #[test]
    fn realtime_gi_fills_its_volumes() {
        use umbara_scene::components::RealtimeGiVolume;
        let mut scene = Scene::new("t");
        scene.settings.realtime_gi.enabled = true;
        let bounds = |s: &Scene| realtime_gi(s, true).and_then(|g| g.bounds);
        assert_eq!(bounds(&scene), None);
        let hall = scene.spawn("Hall", None);
        scene.set_transform(
            hall,
            Transform {
                position: Vec3::new(0.0, 5.0, 0.0),
                rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                scale: Vec3::new(2.0, 1.0, 1.0),
            },
        );
        scene.insert(
            hall,
            RealtimeGiVolume {
                enabled: true,
                size: Vec3::new(10.0, 4.0, 6.0),
            },
        );
        // Scaled along its x (20 m), then turned: 20 m along z, 6 along x.
        let Some((lo, hi)) = bounds(&scene) else {
            unreachable!("a volume")
        };
        assert!((lo - Vec3::new(-3.0, 3.0, -10.0)).length() < 1e-4, "{lo}");
        assert!((hi - Vec3::new(3.0, 7.0, 10.0)).length() < 1e-4, "{hi}");
        let porch = scene.spawn("Porch", None);
        scene.set_transform(porch, Transform::from_position(Vec3::new(10.0, 0.0, 0.0)));
        scene.insert(porch, RealtimeGiVolume::default());
        let Some((lo, hi)) = bounds(&scene) else {
            unreachable!("two volumes")
        };
        assert!((lo - Vec3::new(-3.0, -4.0, -10.0)).length() < 1e-4, "{lo}");
        assert!((hi - Vec3::new(20.0, 7.0, 10.0)).length() < 1e-4, "{hi}");
        scene.insert(
            porch,
            RealtimeGiVolume {
                enabled: false,
                ..Default::default()
            },
        );
        scene.set_active(hall, false);
        assert_eq!(bounds(&scene), None);
    }

    /// The scene's physical sky and clouds as the renderer takes them: the wind blowing where
    /// its direction says (degrees round from +Z towards +X), nothing out of range; no clouds
    /// while they're off.
    #[test]
    fn the_lighting_settings_give_the_physical_sky_its_clouds() {
        let mut l = Lighting {
            sky: settings::SkyMode::Physical,
            haze: 2.0,
            clouds: true,
            cloud_coverage: 1.5,
            cloud_wind_speed: 20.0,
            cloud_wind_direction: 90.0,
            ..Default::default()
        };
        let mut cache = AssetCache::default();
        let sun = (Vec3::NEG_Y, Vec3::ONE);
        let env = environment(&l, sun, &NoAssets, &mut cache);
        assert_eq!(env.sky, SkyMode::Physical);
        assert_eq!(env.haze, 2.0);
        let Some(c) = env.clouds else {
            unreachable!("clouds on")
        };
        assert_eq!(c.coverage, 1.0);
        assert!(
            (c.wind - glam::Vec2::new(20.0, 0.0)).length() < 1e-4,
            "{}",
            c.wind
        );
        l.cloud_wind_direction = 180.0;
        let Some(c) = environment(&l, sun, &NoAssets, &mut cache).clouds else {
            unreachable!()
        };
        assert!(
            (c.wind - glam::Vec2::new(0.0, -20.0)).length() < 1e-4,
            "{}",
            c.wind
        );
        l.clouds = false;
        assert!(environment(&l, sun, &NoAssets, &mut cache).clouds.is_none());
    }

    struct NoAssets;

    impl AssetSource for NoAssets {
        fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, g: &str) -> Result<ImageData, String> {
            Err(g.to_owned())
        }
        fn load_material(&self, g: &str) -> Result<MaterialData, String> {
            Err(g.to_owned())
        }
        fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
            Default::default()
        }
        fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
            Err(g.to_owned())
        }
        fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
            Err(g.to_owned())
        }
        fn load_text(&self, g: &str) -> Result<String, String> {
            Err(g.to_owned())
        }
    }

    /// A profile's text, changeable (as its file is by an edit, and by undo).
    struct OneProfile(std::cell::RefCell<String>);

    impl AssetSource for OneProfile {
        fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, g: &str) -> Result<ImageData, String> {
            Err(g.to_owned())
        }
        fn load_material(&self, g: &str) -> Result<MaterialData, String> {
            Err(g.to_owned())
        }
        fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
            Default::default()
        }
        fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
            Err(g.to_owned())
        }
        fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
            Err(g.to_owned())
        }
        fn load_text(&self, _: &str) -> Result<String, String> {
            Ok(self.0.borrow().clone())
        }
    }

    /// A camera's frustum (what the occlusion preview leaves out beyond, a camera picked):
    /// what's in front of it in, what's behind, aside or past its far plane out.
    #[test]
    fn a_cameras_frustum_holds_what_it_draws() {
        // A camera 2 m up looking along -Z (its default), 60° and 0.3 to 100 m.
        let cam = umbara_scene::components::Camera {
            field_of_view: 60.0,
            near: 0.3,
            far: 100.0,
            ..Default::default()
        };
        let world = Mat4::from_translation(Vec3::new(0.0, 2.0, 0.0));
        let Some(cv) =
            umbara_scene::camera::CameraView::new(&cam, world, [16.0, 9.0], [0.0, 0.0, 1.0, 1.0])
        else {
            unreachable!("a camera view")
        };
        let planes = view_planes(cv.proj * cv.view);
        // In front: seen; behind, far to the side, past its far plane: not.
        assert!(sphere_in_view(&planes, Vec3::new(0.0, 2.0, -10.0), 1.0));
        assert!(!sphere_in_view(&planes, Vec3::new(0.0, 2.0, 10.0), 1.0));
        assert!(!sphere_in_view(&planes, Vec3::new(60.0, 2.0, -10.0), 1.0));
        assert!(!sphere_in_view(&planes, Vec3::new(0.0, 2.0, -130.0), 1.0));
        // Big enough to reach into it from the side: seen.
        assert!(sphere_in_view(&planes, Vec3::new(20.0, 2.0, -10.0), 15.0));
    }

    /// A vertex cache plays on its entity's mesh (its time, or the frames' as it plays),
    /// and a Surface Attachment rides the surface it moves: an entity over a plane lifted a
    /// meter a second by its cache is drawn a meter higher after a second.
    #[test]
    fn vertex_caches_play_and_carry_what_rides_them() {
        use umbara_assets::vertex_cache::VertexCacheData;
        use umbara_scene::deform::{SurfaceAttachment, VertexCache};
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        // Two samples a second apart: the plane as it is, then a meter up.
        let rest = plane.positions.clone();
        let up: Vec<[f32; 3]> = rest.iter().map(|p| [p[0], p[1] + 1.0, p[2]]).collect();
        let data = VertexCacheData {
            points: rest.len(),
            start: 0.0,
            step: 30.0,
            positions: [rest, up].concat(),
        };
        struct Cached(Vec<u8>);
        impl AssetSource for Cached {
            fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
                Err(g.to_owned())
            }
            fn load_image(&self, g: &str) -> Result<ImageData, String> {
                Err(g.to_owned())
            }
            fn load_material(&self, g: &str) -> Result<MaterialData, String> {
                Err(g.to_owned())
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                Default::default()
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                Err(g.to_owned())
            }
            fn load_vertex_cache(&self, g: &str) -> Result<Vec<u8>, String> {
                match g {
                    "lift" => Ok(self.0.clone()),
                    _ => Err(g.to_owned()),
                }
            }
        }
        let src = Cached(data.to_pc2());
        let mut scene = Scene::new("t");
        let floor = scene.spawn("Floor", None);
        scene.insert(
            floor,
            MeshRenderer {
                mesh: umbara_scene::components::MeshRef::new("builtin:plane"),
                ..Default::default()
            },
        );
        scene.insert(
            floor,
            VertexCache {
                cache: umbara_scene::components::VertexCacheRef::new("lift"),
                play: false,
                time: 0.5,
                ..Default::default()
            },
        );
        let rider = scene.spawn("Rider", None);
        scene.set_transform(rider, Transform::from_position(Vec3::new(0.5, 0.25, 0.5)));
        scene.insert(
            rider,
            SurfaceAttachment {
                target: scene.id(floor),
                ..Default::default()
            },
        );
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        // Half way: half a meter up, the rider where it stood (it found its hold there).
        let pass = world_pass(&scene, &src, &mut cache, &mut state);
        let rider_at = |pass: &WorldPass| pass.matrix(rider).w_axis.truncate();
        assert!(rider_at(&pass).abs_diff_eq(Vec3::new(0.5, 0.25, 0.5), 1e-4));
        let objects = objects(&scene, &pass, &src, &mut cache, &mut state, &|_| false);
        let Some(o) = objects.iter().find(|o| o.entity == floor) else {
            unreachable!("drawn")
        };
        assert!(o.item.mesh_key.contains("@cache"), "{}", o.item.mesh_key);
        assert!(
            o.item
                .mesh
                .positions
                .iter()
                .all(|p| (p[1] - 0.5).abs() < 1e-4)
        );
        // At its end: a meter up, the rider half a meter higher than it was found.
        let mut vc = scene.get::<VertexCache>(floor).unwrap_or_default();
        vc.time = 1.0;
        scene.insert(floor, vc);
        let pass = world_pass(&scene, &src, &mut cache, &mut state);
        assert!(
            rider_at(&pass).abs_diff_eq(Vec3::new(0.5, 0.75, 0.5), 1e-4),
            "{}",
            rider_at(&pass)
        );
    }

    /// A cloth is drawn where physics last put its vertices (its pose), in place of its mesh.
    #[test]
    fn cloth_is_drawn_as_posed() {
        let mut scene = Scene::default_3d("t");
        let Some(ground) = scene.find("Ground") else {
            unreachable!()
        };
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let lifted: Vec<[f32; 3]> = plane
            .positions
            .iter()
            .map(|p| [p[0], p[1] + 2.0, p[2]])
            .collect();
        scene.insert(
            ground,
            umbara_scene::deform::ClothPose {
                positions: Arc::new(lifted),
                normals: Arc::new(plane.normals.clone()),
                revision: 1,
            },
        );
        let mut state = FrameState::default();
        let cams = frame(&scene, &mut state);
        let Some(item) = cams[0].items.iter().find(|i| i.mesh_key.contains("@cloth")) else {
            unreachable!("drawn as cloth")
        };
        assert!(
            item.mesh
                .positions
                .iter()
                .all(|p| (p[1] - 2.0).abs() < 1e-5)
        );
        assert_eq!(item.mesh.max.y, 2.0);
    }

    /// Wind zones add up to the view's wind: directional ones along their forward, swelling
    /// and dropping with their pulses; spherical ones blowing out from where they are, to
    /// their radius; disabled ones not at all.
    #[test]
    fn wind_zones_blow_through_the_view() {
        use umbara_scene::components::Transform;
        let mut scene = Scene::new("t");
        assert_eq!(wind(&scene, 0.0), Wind::default());
        let breeze = scene.spawn("Breeze", None);
        // Turned to blow along +X (its forward is -Z).
        scene.set_transform(
            breeze,
            Transform {
                rotation: glam::Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
                ..Transform::default()
            },
        );
        scene.insert(
            breeze,
            WindZone {
                main: 2.0,
                turbulence: 0.5,
                pulse_magnitude: 0.5,
                pulse_frequency: 0.25,
                ..WindZone::default()
            },
        );
        let fan = scene.spawn("Fan", None);
        scene.set_transform(
            fan,
            Transform {
                position: Vec3::new(10.0, 0.0, 0.0),
                ..Transform::default()
            },
        );
        scene.insert(
            fan,
            WindZone {
                mode: WindZoneMode::Spherical,
                radius: 4.0,
                main: 3.0,
                pulse_magnitude: 0.0,
                ..WindZone::default()
            },
        );
        let off = scene.spawn("Off", None);
        scene.insert(
            off,
            WindZone {
                enabled: false,
                main: 50.0,
                ..WindZone::default()
            },
        );
        // A second in: a quarter of the breeze's pulse, at its strongest.
        let w = wind(&scene, 1.0);
        assert!(
            w.direction.abs_diff_eq(Vec3::new(3.0, 0.0, 0.0), 1e-4),
            "{w:?}"
        );
        assert!((w.turbulence - 0.5).abs() < 1e-5);
        assert_eq!(w.spheres.len(), 1);
        // Three seconds in: at its weakest.
        let calm = wind(&scene, 3.0);
        assert!(
            calm.direction.abs_diff_eq(Vec3::new(1.0, 0.0, 0.0), 1e-4),
            "{calm:?}"
        );
        // Halfway out from the fan, towards +Z: half its strength, outwards, on the breeze.
        let at = w.at(Vec3::new(10.0, 0.0, 2.0));
        assert!(
            at.abs_diff_eq(glam::Vec4::new(3.0, 0.0, 1.5, 1.0), 1e-4),
            "{at}"
        );
        // Out of its reach: the breeze alone.
        let far = w.at(Vec3::new(20.0, 0.0, 0.0));
        assert!(
            far.abs_diff_eq(glam::Vec4::new(3.0, 0.0, 0.0, 0.5), 1e-4),
            "{far}"
        );
    }

    /// Lights' cookies reach the view: loaded once however many lights share one, each
    /// light pointing at its own; point lights and pictures that don't load go without.
    #[test]
    fn cookies_reach_the_view() {
        use umbara_scene::components::{LightKind as Kind, TextureRef};
        struct Slides;
        impl AssetSource for Slides {
            fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
                Err(g.to_owned())
            }
            fn load_image(&self, g: &str) -> Result<ImageData, String> {
                match g {
                    "slide" | "clouds" => Ok(ImageData {
                        width: 2,
                        height: 2,
                        rgba: vec![200; 16],
                        ..Default::default()
                    }),
                    _ => Err(g.to_owned()),
                }
            }
            fn load_material(&self, g: &str) -> Result<MaterialData, String> {
                Err(g.to_owned())
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                Default::default()
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                Err(g.to_owned())
            }
        }
        let mut scene = Scene::new("t");
        for (name, kind, cookie) in [
            ("Spot", Kind::Spot, "slide"),
            ("Window", Kind::Area, "slide"),
            ("Bulb", Kind::Point, "slide"),
            ("Sun", Kind::Directional, "clouds"),
            ("Lost", Kind::Pyramid, "missing"),
        ] {
            let e = scene.spawn(name, None);
            scene.insert(
                e,
                LightComponent {
                    kind,
                    cookie: TextureRef::new(cookie),
                    cookie_size: glam::Vec2::new(30.0, 20.0),
                    ..Default::default()
                },
            );
        }
        let mut cache = AssetCache::default();
        let (lit, cookies) =
            lights_with_cookies(&scene, ShadowFiltering::PerLight, &Slides, &mut cache);
        let keys: Vec<&str> = cookies.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, ["slide", "clouds"]);
        let index = |kind: LightKind| {
            lit.iter()
                .find(|l| l.kind == kind)
                .and_then(|l| l.cookie)
                .map(|c| (c.index, c.size))
        };
        assert_eq!(index(LightKind::Spot).map(|c| c.0), Some(0));
        assert_eq!(index(LightKind::Area).map(|c| c.0), Some(0));
        assert_eq!(index(LightKind::Point), None);
        assert_eq!(
            index(LightKind::Directional),
            Some((1, glam::Vec2::new(30.0, 20.0)))
        );
        assert_eq!(index(LightKind::Pyramid), None);
        // Without assets to load them from: none.
        assert!(
            lights(&scene, ShadowFiltering::PerLight)
                .iter()
                .all(|l| l.cookie.is_none())
        );
    }

    /// Light layers reach the renderer: each renderer's and light's, and whether they're on.
    #[test]
    fn light_layers_reach_the_renderer() {
        let mut scene = Scene::default_3d("t");
        let Some(ground) = scene.find("Ground") else {
            unreachable!()
        };
        let mut mr = scene.get::<MeshRenderer>(ground).unwrap_or_default();
        assert_eq!(mr.light_layers, 1, "on Default");
        mr.light_layers = 0b100;
        scene.insert(ground, mr);
        let lit = scene.spawn("Lamp", None);
        scene.insert(
            lit,
            LightComponent {
                light_layers: 0b110,
                ..Default::default()
            },
        );
        let mut state = FrameState::default();
        let cams = frame(&scene, &mut state);
        assert!(cams[0].items.iter().any(|i| i.light_layers == 0b100));
        let lights = lights(&scene, ShadowFiltering::PerLight);
        assert!(lights.iter().any(|l| l.layers == 0b110));
        let mut g = GraphicsSettings::default();
        assert!(!quality(&g).light_layers, "off by default");
        g.light_layers = true;
        assert!(quality(&g).light_layers);
        assert!(!quality(&g).ray_tracing, "ray tracing off by default");
        g.ray_tracing = true;
        assert!(quality(&g).ray_tracing);
        assert!(
            !quality(&g).ray_traced_shadows,
            "traced shadows off by default"
        );
        g.ray_traced_shadows = true;
        assert!(quality(&g).ray_traced_shadows);
    }

    /// The project's shadow settings as the renderer takes them: each light's filter (its own,
    /// or the project's for every light), the cascades, where they split, how soft.
    #[test]
    fn shadow_settings_reach_the_renderer() {
        // Lights' filters: their own, or every one the project's.
        let mut scene = Scene::new("t");
        for (name, shadows) in [("Hard", ShadowType::Hard), ("Pcss", ShadowType::Pcss)] {
            let e = scene.spawn(name, None);
            scene.insert(
                e,
                LightComponent {
                    shadows,
                    ..Default::default()
                },
            );
        }
        let filters = |f: ShadowFiltering| -> Vec<Option<ShadowFilter>> {
            lights(&scene, f)
                .iter()
                .map(|l| l.shadow.map(|s| s.filter))
                .collect()
        };
        use ShadowFilter as F;
        assert_eq!(
            filters(ShadowFiltering::PerLight),
            [Some(F::Hard), Some(F::Pcss)]
        );
        assert_eq!(
            filters(ShadowFiltering::Soft),
            [Some(F::Soft), Some(F::Soft)]
        );
        assert_eq!(
            filters(ShadowFiltering::Pcss),
            [Some(F::Pcss), Some(F::Pcss)]
        );
        assert_eq!(
            filters(ShadowFiltering::Hard),
            [Some(F::Hard), Some(F::Hard)]
        );
        // The settings: the cascades, where they split, how soft.
        let g = GraphicsSettings {
            shadows: ShadowQuality::Low,
            shadow_cascades: 4,
            cascade_split: 0.25,
            shadow_filtering: ShadowFiltering::Hard,
            shadow_softness: 2.0,
            ..Default::default()
        };
        let q = quality(&g);
        assert_eq!((q.shadow_resolution, q.shadow_cascades), (1024, 4));
        assert_eq!((q.cascade_split, q.shadow_softness), (0.25, 2.0));
        assert!(!q.soft_shadows, "hard: every shadow");
        assert!(quality(&GraphicsSettings::default()).soft_shadows);
        // Textures: their full size by default, an eighth at Very Low.
        assert_eq!(quality(&GraphicsSettings::default()).texture_reduction, 0);
        let low = GraphicsSettings {
            texture_quality: umbara_scene::settings::TextureQuality::VeryLow,
            ..Default::default()
        };
        assert_eq!(quality(&low).texture_reduction, 3);
    }

    /// A profile changed and read again is the new one, even when its new text lands where
    /// the old was (edits and undos that flip a value: texts of the same size, one after
    /// another).
    #[test]
    fn a_profile_read_again_is_the_new_one() {
        let mut p = PostProfile::default();
        let src = OneProfile(std::cell::RefCell::new(p.to_ron()));
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let read = |cache: &mut AssetCache, state: &mut FrameState| {
            profile(&src, cache, state, "p").map(|p| p.vignette.enabled)
        };
        assert_eq!(read(&mut cache, &mut state), Some(p.vignette.enabled));
        for _ in 0..50 {
            p.vignette.enabled = !p.vignette.enabled;
            *src.0.borrow_mut() = p.to_ron();
            cache.invalidate(&["p".to_owned()]);
            assert_eq!(read(&mut cache, &mut state), Some(p.vignette.enabled));
        }
    }

    /// Depth of field focuses where its volume says, or, taking the focus from the camera,
    /// at the camera's focus distance (none given, as for the editor's view: the volume's).
    #[test]
    fn depth_of_field_can_focus_where_the_camera_does() {
        let look = |mode: FocusDistanceMode, camera_focus: Option<f32>| {
            let p = PostProfile {
                depth_of_field: umbara_scene::components::DepthOfFieldEffect {
                    enabled: true,
                    mode: DepthOfFieldMode::Physical,
                    focus_distance: 5.0,
                    focus_distance_mode: mode,
                    ..Default::default()
                },
                ..Default::default()
            };
            let src = OneProfile(std::cell::RefCell::new(p.to_ron()));
            let graphics = GraphicsSettings {
                post_profile: umbara_scene::components::PostProfileRef("p".to_owned()),
                ..Default::default()
            };
            let mut quality = quality(&graphics);
            let (post, _) = camera_look(
                &Scene::new("t"),
                Vec3::ZERO,
                u32::MAX,
                true,
                camera_focus,
                &graphics,
                &src,
                &mut AssetCache::default(),
                &mut FrameState::default(),
                &mut quality,
            );
            post.dof_focus_distance
        };
        assert_eq!(look(FocusDistanceMode::Volume, Some(2.0)), 5.0);
        assert_eq!(look(FocusDistanceMode::Camera, Some(2.0)), 2.0);
        assert_eq!(look(FocusDistanceMode::Camera, None), 5.0, "no camera's");
        assert_eq!(
            look(FocusDistanceMode::Camera, Some(0.0)),
            0.01,
            "kept above 0"
        );
    }

    /// What scripts set on a volume's effects (`volume.bloom.intensity`) changes what that
    /// volume brings, by its weight: on over its profile's off, off over its profile's on
    /// (fading out what's under it). The profile asset stays as it is (the default profile,
    /// the same asset, still has its vignette under a volume at no weight).
    #[test]
    fn a_volumes_effects_are_its_own() {
        use umbara_scene::components::{PostProfileRef, Volume};
        use umbara_scene::settings::{PostOverride, PostValue};
        let mut p = PostProfile::default();
        p.vignette.enabled = true;
        p.vignette.intensity = 0.3;
        let src = OneProfile(std::cell::RefCell::new(p.to_ron()));
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let set = |path: &str, value: PostValue| PostOverride {
            path: path.to_owned(),
            value,
        };
        let graphics = GraphicsSettings {
            post_profile: PostProfileRef("p".to_owned()),
            ..Default::default()
        };
        let mut scene = Scene::new("t");
        let e = scene.spawn("Volume", None);
        let volume = |weight: f32| Volume {
            profile: PostProfileRef("p".to_owned()),
            weight,
            overrides: vec![
                set("vignette.enabled", PostValue::Bool(false)),
                set("bloom.enabled", PostValue::Bool(true)),
                set("bloom.intensity", PostValue::Number(0.75)),
            ],
            ..Default::default()
        };
        scene.insert(e, volume(1.0));
        let mut look = |scene: &Scene, on: bool| {
            camera_profile(
                scene,
                Vec3::ZERO,
                u32::MAX,
                on,
                &graphics,
                &src,
                &mut cache,
                &mut state,
            )
        };
        let shown = look(&scene, true);
        assert!(!shown.vignette.enabled, "off, over its profile's");
        assert!(
            shown.bloom.enabled && (shown.bloom.intensity - 0.75).abs() < 1e-6,
            "on, as set"
        );
        let none = look(&scene, false);
        assert!(!none.bloom.enabled, "no post-processing: none");
        scene.insert(e, volume(0.0));
        let under = look(&scene, true);
        assert!(
            under.vignette.enabled && !under.bloom.enabled,
            "the profile itself untouched"
        );
    }

    fn frame(scene: &Scene, state: &mut FrameState) -> Vec<CameraDraw> {
        let mut cache = AssetCache::default();
        let input = FrameInput {
            size: [160, 90],
            dt: 1.0 / 60.0,
        };
        cameras(
            scene,
            &NoAssets,
            &mut cache,
            state,
            &GraphicsSettings::default(),
            input,
            &|_| false,
        )
    }

    /// A model's clips carry the rest pose of the bones they move, for other skeletons.
    #[test]
    fn model_clips_carry_their_rest_pose() {
        use umbara_assets::{ChannelProperty, ModelAnimation, ModelChannel, ModelData, ModelNode};
        let node = |name: &str, y: f32, children: Vec<usize>| ModelNode {
            name: name.into(),
            position: Vec3::new(0.0, y, 0.0),
            rotation: Quat::from_rotation_y(y),
            scale: Vec3::ONE,
            meshes: Vec::new(),
            children,
            light: None,
            camera: None,
            skin: None,
            hidden: false,
            collider: None,
        };
        let model = ModelData {
            nodes: vec![
                node("Armature", 0.0, vec![1]),
                node("Hips", 1.0, Vec::new()),
            ],
            roots: vec![0],
            animations: vec![ModelAnimation {
                name: "Walk".into(),
                channels: vec![ModelChannel {
                    node: 1,
                    property: ChannelProperty::Rotation,
                    times: vec![0.0, 1.0],
                    values: vec![[0.0, 0.0, 0.0, 1.0]; 2],
                    step: false,
                }],
            }],
            ..Default::default()
        };
        let Some(clip) = model_clip(&model, 0) else {
            unreachable!()
        };
        assert_eq!(clip.rest.len(), 1);
        assert_eq!(clip.rest[0].path, "Armature/Hips");
        assert_eq!(clip.rest[0].position, Vec3::Y);
        assert!(
            clip.rest[0]
                .rotation
                .abs_diff_eq(Quat::from_rotation_y(1.0), 1e-6)
        );
    }

    /// Siblings of one name in a model (as some files have): each one's tracks move its own
    /// entity, not the first of that name twice (the second's last, standing as the first).
    #[test]
    fn model_siblings_of_one_name_keep_their_own_tracks() {
        use umbara_assets::{ChannelProperty, ModelAnimation, ModelChannel, ModelData, ModelNode};
        let node = |name: &str, children: Vec<usize>| ModelNode {
            name: name.into(),
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            meshes: Vec::new(),
            children,
            light: None,
            camera: None,
            skin: None,
            hidden: false,
            collider: None,
        };
        let moves = |n: usize, y: f32| ModelChannel {
            node: n,
            property: ChannelProperty::Translation,
            times: vec![0.0],
            values: vec![[0.0, y, 0.0, 0.0]],
            step: false,
        };
        let model = ModelData {
            nodes: vec![
                node("Top", vec![1, 2, 3]),
                node("Box", vec![4]),
                node("Box", Vec::new()),
                node("Lid", Vec::new()),
                node("Pin", Vec::new()),
            ],
            roots: vec![0],
            animations: vec![ModelAnimation {
                name: "Open".into(),
                channels: vec![moves(1, 1.0), moves(2, 2.0), moves(4, 3.0)],
            }],
            ..Default::default()
        };
        assert_eq!(node_path(&model, 1), "Top/Box");
        assert_eq!(node_path(&model, 2), "Top/Box#1");
        assert_eq!(node_path(&model, 3), "Top/Lid");
        assert_eq!(node_path(&model, 4), "Top/Box/Pin");
        let Some(clip) = model_clip(&model, 0) else {
            unreachable!()
        };
        // Placed as the model has it: the top's children in order.
        let mut scene = Scene::default_3d("t");
        let top = scene.spawn("Top", None);
        let first = scene.spawn("Box", Some(top));
        let second = scene.spawn("Box", Some(top));
        let pin = scene.spawn("Pin", Some(first));
        assert_eq!(
            umbara_scene::animation::apply(&mut scene, top, &clip, 0.0),
            3
        );
        let y = |s: &Scene, e| s.transform(e).position.y;
        assert_eq!(y(&scene, first), 1.0);
        assert_eq!(y(&scene, second), 2.0);
        assert_eq!(y(&scene, pin), 3.0);
        // With the second left out (a scene that keeps one of them): the first keeps its
        // own track, the other's moves nothing.
        let mut one = Scene::default_3d("t");
        let top = one.spawn("Top", None);
        let only = one.spawn("Box", Some(top));
        assert_eq!(umbara_scene::animation::apply(&mut one, top, &clip, 0.0), 1);
        assert_eq!(y(&one, only), 1.0);
    }

    /// A decal goes to the renderer as its box (turned, placed and sized), with its colour
    /// and picture; switched off, it doesn't.
    #[test]
    fn decals_go_to_the_gpu() {
        use umbara_scene::decal::Decal;
        let mut scene = Scene::default_3d("t");
        let d = scene.spawn("Mark", None);
        scene.set_transform(d, Transform::from_position(Vec3::new(2.0, 0.1, 2.0)));
        scene.insert(
            d,
            Decal {
                size: Vec3::new(2.0, 1.0, 0.5),
                opacity: 0.5,
                ..Default::default()
            },
        );
        let mut state = FrameState::default();
        let cams = frame(&scene, &mut state);
        let Some(g) = cams[0].view.decals.first() else {
            unreachable!("its box goes to the GPU")
        };
        assert!(
            g.world
                .transform_point3(Vec3::new(0.5, 0.0, 0.0))
                .abs_diff_eq(Vec3::new(3.0, 0.1, 2.0), 1e-4)
        );
        assert_eq!(g.color[3], 0.5);
        assert!(
            cams[0]
                .items
                .iter()
                .all(|i| !i.mesh_key.starts_with("decal:"))
        );
        // Mesh renderers say whether they receive decals.
        let Some(ground) = scene.find("Ground") else {
            unreachable!()
        };
        let mut mr = scene.get::<MeshRenderer>(ground).unwrap_or_default();
        mr.receive_decals = false;
        scene.insert(ground, mr);
        let cams = frame(&scene, &mut state);
        assert!(cams[0].items.iter().any(|i| !i.receive_decals));
        scene.insert(
            d,
            Decal {
                enabled: false,
                ..Default::default()
            },
        );
        assert!(frame(&scene, &mut state)[0].view.decals.is_empty());
    }

    /// A particle system that has run shows as one mesh of quads facing the camera, in the
    /// world, with room for its most particles; additive ones get an additive material.
    /// A capture replays particle systems' last moments: drawn as they were a while ago, with
    /// as many fewer births as their rate had then, for as long as their particles live.
    #[test]
    fn captures_replay_particles_as_they_were() {
        use umbara_scene::particles::{self, ParticleSystem};
        let mut scene = Scene::default_3d("t");
        let e = scene.spawn("Smoke", None);
        scene.insert(
            e,
            ParticleSystem {
                rate: 10.0,
                lifetime_min: 1.0,
                lifetime_max: 2.0,
                ..Default::default()
            },
        );
        for _ in 0..180 {
            particles::step_all(&mut scene, 1.0 / 60.0, Vec3::ZERO);
        }
        assert!(
            (particles_replay(&scene, 4.0) - 2.0).abs() < 1e-6,
            "its longest life"
        );
        assert!(
            (particles_replay(&scene, 0.5) - 0.5).abs() < 1e-6,
            "at most the limit"
        );
        let mut state = FrameState::default();
        let now = frame(&scene, &mut state)[0].view.particles[0].clone();
        assert!(
            now.born >= 29 && now.time > 2.9,
            "{} at {}",
            now.born,
            now.time
        );
        state.set_particles_back(1.5);
        let then = frame(&scene, &mut state)[0].view.particles[0].clone();
        assert!((then.time - (now.time - 1.5)).abs() < 1e-9);
        assert_eq!(
            then.born,
            (now.born as f64 * then.time / now.time).floor() as u64
        );
        state.set_particles_back(10.0);
        let start = frame(&scene, &mut state)[0].view.particles[0].clone();
        assert_eq!((start.born, start.time), (0, 0.0), "not before it started");
    }

    /// A capture's replay keeps what scripts emitted (a confetti burst's colours): their
    /// particles are born when they were emitted, not by the even rate, with what was asked.
    #[test]
    fn captures_replay_scripts_emissions_when_they_were_made() {
        use umbara_scene::particles::{self, EmitParams, ParticleSystem};
        let mut scene = Scene::default_3d("t");
        let e = scene.spawn("Confetti", None);
        scene.insert(
            e,
            ParticleSystem {
                rate: 0.0,
                lifetime_min: 3.0,
                lifetime_max: 3.0,
                ..Default::default()
            },
        );
        let red = EmitParams {
            color: Some((umbara_scene::components::Color::rgb(1.0, 0.0, 0.0), 1.0)),
            ..Default::default()
        };
        for i in 0..120 {
            if i == 60 {
                particles::emit_with(&mut scene, e, 40, red);
            }
            particles::step_all(&mut scene, 1.0 / 60.0, Vec3::ZERO);
        }
        let mut state = FrameState::default();
        let now = frame(&scene, &mut state)[0].view.particles[0].clone();
        assert_eq!(now.born, 40);
        state.set_particles_back(1.5);
        let before = frame(&scene, &mut state)[0].view.particles[0].clone();
        assert_eq!(before.born, 0, "not yet emitted half a second in");
        assert_eq!(before.emissions.len(), 1, "but kept for when it is");
        state.set_particles_back(0.5);
        let after = frame(&scene, &mut state)[0].view.particles[0].clone();
        assert_eq!(after.born, 40, "all of it, though the even rate says 30");
        assert_eq!(after.emissions[0].color, Some([1.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn particle_systems_go_to_the_gpu() {
        use umbara_scene::particles::{self, ParticleBlend, ParticleSystem};
        let mut scene = Scene::default_3d("t");
        let e = scene.spawn("Sparks", None);
        scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 1.0, 0.0)));
        scene.insert(
            e,
            ParticleSystem {
                rate: 0.0,
                max_particles: 8,
                blend: ParticleBlend::Additive,
                ..Default::default()
            },
        );
        let mut state = FrameState::default();
        assert!(
            frame(&scene, &mut state)[0].view.particles.is_empty(),
            "not running yet"
        );
        particles::emit(&mut scene, e, 3);
        let cams = frame(&scene, &mut state);
        let Some(d) = cams[0].view.particles.first() else {
            unreachable!("its emitter runs")
        };
        assert_eq!((d.born, d.max, d.additive), (3, 8, true));
        assert_eq!((d.colors[0][3], d.colors[15][3]), (1.0, 0.0), "fading out");
        assert!((d.world.w_axis.y - 1.0).abs() < 1e-5);
        // No quads built on the CPU any more.
        assert!(
            cams[0]
                .items
                .iter()
                .all(|i| !i.mesh_key.starts_with("particles:"))
        );
        // The CPU counts the living with the GPU's lifetimes.
        for n in 0..50 {
            assert_eq!(
                particles::lifetime(7, n, 1.0, 2.0),
                umbara_render::particle_lifetime(7, n, 1.0, 2.0)
            );
        }
        // A camera that doesn't see its layer doesn't get it.
        scene.set_layer(e, 5);
        let Some(cam) = scene.main_camera() else {
            unreachable!()
        };
        let mut c = scene.get::<Camera>(cam).unwrap_or_default();
        c.culling_mask = !(1 << 5);
        scene.insert(cam, c);
        assert!(frame(&scene, &mut state)[0].view.particles.is_empty());
    }

    /// How long building a frame of 3000 renderers takes (in a release build:
    /// `cargo test --release -p umbara_runtime --lib frame_building_time -- --ignored
    /// --nocapture`).
    #[test]
    #[ignore]
    fn frame_building_time() {
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        for g in 0..30 {
            let group = scene.spawn(&format!("Group {g}"), None);
            for i in 0..100 {
                let Some(c) = scene.duplicate(cube) else {
                    unreachable!("copied");
                };
                scene.set_parent(c, Some(group), None);
                scene.set_transform(
                    c,
                    umbara_scene::components::Transform::from_position(Vec3::new(
                        i as f32, 0.0, g as f32,
                    )),
                );
            }
        }
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let graphics = GraphicsSettings::default();
        let mut frame = || {
            cameras(
                &scene,
                &NoAssets,
                &mut cache,
                &mut state,
                &graphics,
                FrameInput {
                    size: [1280, 720],
                    dt: 1.0 / 60.0,
                },
                &|_| false,
            )
        };
        for _ in 0..20 {
            frame();
        }
        umbara_assets::profile::set_recording(true);
        let _ = umbara_assets::profile::end_frame();
        let start = std::time::Instant::now();
        let n = 300;
        let mut scopes: std::collections::BTreeMap<String, f64> = Default::default();
        for _ in 0..n {
            let cams = frame();
            std::hint::black_box(cams);
            for s in umbara_assets::profile::end_frame()
                .map(|f| f.scopes)
                .unwrap_or_default()
            {
                *scopes.entry(s.name.to_string()).or_default() += f64::from(s.ms);
            }
        }
        let per = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
        println!("a frame built: {per:.3} ms");
        for (name, ms) in scopes {
            println!("  {:.3} ms  {name}", ms / f64::from(n));
        }
    }

    /// Renderers of the same mesh share its key (the renderer sorts and groups by it, by
    /// pointer first): a key each, they were compared letter by letter.
    #[test]
    fn renderers_of_a_mesh_share_its_key() {
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let Some(twin) = scene.duplicate(cube) else {
            unreachable!("copied");
        };
        let mut cache = AssetCache::default();
        let cams = cameras(
            &scene,
            &NoAssets,
            &mut cache,
            &mut FrameState::default(),
            &GraphicsSettings::default(),
            FrameInput {
                size: [64, 64],
                dt: 0.1,
            },
            &|_| false,
        );
        let key = |e: Entity| {
            cams.iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(e))
                .map(|i| i.mesh_key.clone())
        };
        let (Some(a), Some(b)) = (key(cube), key(twin)) else {
            unreachable!("both drawn");
        };
        assert!(Arc::ptr_eq(&a, &b), "{a} and {b}");
    }

    fn first_mesh(scene: &Scene) -> Entity {
        let Some(e) = scene
            .walk()
            .into_iter()
            .find(|&e| scene.get::<MeshRenderer>(e).is_some())
        else {
            unreachable!("the default scene has a cube")
        };
        e
    }

    /// A sprite sheet's frame as a Mesh Renderer's texture: the sheet's texture, the material's
    /// coordinates in the frame's part of it.
    #[test]
    fn sprite_frames_show_their_part_of_the_sheet() {
        struct Sheet;
        impl AssetSource for Sheet {
            fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
                Err(g.to_owned())
            }
            fn load_image(&self, _: &str) -> Result<ImageData, String> {
                Ok(ImageData {
                    width: 4,
                    height: 2,
                    rgba: vec![255; 32],
                    ..Default::default()
                })
            }
            fn load_material(&self, g: &str) -> Result<MaterialData, String> {
                Err(g.to_owned())
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                umbara_assets::TextureImport {
                    columns: 4,
                    rows: 2,
                    ..Default::default()
                }
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                Err(g.to_owned())
            }
        }
        let scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        if let Ok(mut mr) = scene.world().get::<&mut MeshRenderer>(cube) {
            mr.texture = umbara_scene::components::TextureRef::new("sheet#f5");
        }
        let mut cache = AssetCache::default();
        let cams = cameras(
            &scene,
            &Sheet,
            &mut cache,
            &mut FrameState::default(),
            &GraphicsSettings::default(),
            FrameInput {
                size: [64, 64],
                dt: 0.1,
            },
            &|_| false,
        );
        let m = cams
            .iter()
            .flat_map(|c| &c.items)
            .find(|i| i.id == entity_id(cube))
            .map(|i| i.material.clone());
        let Some(m) = m else {
            unreachable!("the cube is drawn")
        };
        assert_eq!(m.base_map.as_ref().map(|t| t.key.as_str()), Some("sheet"));
        assert_eq!((m.tiling, m.offset), ([0.25, 0.5], [0.25, 0.5]));
    }

    /// A mesh with morph targets is drawn as its entity's Blend Shapes mix it: a mesh of its
    /// own, mixed again only when the weights change; with none, the mesh as it is.
    #[test]
    fn blend_shapes_morph_what_is_drawn() {
        struct Face;
        impl AssetSource for Face {
            fn load_model(&self, _: &str) -> Result<umbara_assets::ModelData, String> {
                let base = MeshData::new(
                    vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    None,
                    None,
                    vec![0, 1, 2],
                )
                .with_morphs(
                    vec![umbara_assets::mesh::MorphTarget {
                        name: "Up".into(),
                        positions: vec![[0.0; 3], [0.0; 3], [0.0, 2.0, 0.0]],
                        normals: Vec::new(),
                    }],
                    Vec::new(),
                );
                Ok(umbara_assets::ModelData {
                    meshes: vec![umbara_assets::ModelMesh {
                        name: "Face".into(),
                        data: Arc::new(base),
                        color: [1.0; 4],
                        texture: None,
                        material: Default::default(),
                    }],
                    ..Default::default()
                })
            }
            fn load_image(&self, g: &str) -> Result<ImageData, String> {
                Err(g.to_owned())
            }
            fn load_material(&self, g: &str) -> Result<MaterialData, String> {
                Err(g.to_owned())
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                Default::default()
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                Err(g.to_owned())
            }
        }
        let mut scene = Scene::default_3d("t");
        let face = scene.spawn("Face", None);
        scene.insert(face, MeshRenderer::with_mesh("face#m0"));
        scene.insert(
            face,
            umbara_scene::components::BlendShapes { weights: vec![0.5] },
        );
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut drawn = |scene: &Scene, state: &mut FrameState| {
            let cams = cameras(
                scene,
                &Face,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            let item = cams
                .iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(face))
                .map(|i| (i.mesh_key.clone(), i.mesh.clone()));
            let Some(item) = item else {
                unreachable!("the face is drawn")
            };
            item
        };
        let (key, mesh) = drawn(&scene, &mut state);
        assert!(key.contains("@morph"), "{key}");
        assert_eq!(mesh.positions[2], [0.0, 2.0, 0.0], "half way up");
        let (_, again) = drawn(&scene, &mut state);
        assert!(Arc::ptr_eq(&mesh, &again), "mixed once");
        scene.insert(
            face,
            umbara_scene::components::BlendShapes { weights: vec![0.0] },
        );
        let (key, mesh) = drawn(&scene, &mut state);
        assert_eq!(&*key, "face#m0");
        assert_eq!(mesh.positions[2], [0.0, 1.0, 0.0]);
    }

    /// A 3D text is made once, again only when it changes (compared as it is).
    #[test]
    fn texts_3d_are_made_again_only_when_they_change() {
        use umbara_scene::components::Text3D;
        let mut scene = Scene::new("t");
        let e = scene.spawn("Score", None);
        scene.insert(
            e,
            Text3D {
                text: "1".into(),
                ..Text3D::default()
            },
        );
        let Some(key) = crate::text3d::renderer(&scene, e).map(|r| r.mesh.0) else {
            unreachable!("a text draws")
        };
        let mut cache = AssetCache::default();
        let mut texts = crate::text3d::Texts3D::default();
        // The glyph atlas is shared (tests running alongside add theirs): a text made again
        // for it changed is right, so looked at between frames it stayed the same in.
        let mut first = None;
        for _ in 0..50 {
            texts.update(&scene, &NoAssets, &mut cache);
            let atlas = crate::text3d::atlas_version();
            let made = umbara_assets::generated::mesh(&key);
            texts.update(&scene, &NoAssets, &mut cache);
            let again = umbara_assets::generated::mesh(&key);
            if crate::text3d::atlas_version() == atlas {
                assert!(
                    made.as_ref()
                        .zip(again.as_ref())
                        .is_some_and(|(a, b)| Arc::ptr_eq(a, b)),
                    "unchanged: not made again"
                );
                first = made;
                break;
            }
        }
        assert!(first.is_some(), "the atlas stayed the same for a frame");
        scene.insert(
            e,
            Text3D {
                text: "123".into(),
                ..Text3D::default()
            },
        );
        texts.update(&scene, &NoAssets, &mut cache);
        let changed = umbara_assets::generated::mesh(&key);
        assert!(
            changed
                .zip(first)
                .is_some_and(|(c, f)| c.positions.len() > f.positions.len()),
            "its new text"
        );
    }

    /// A skinned mesh whose blend shapes change every frame keeps one mix (and its joints'
    /// boxes) at a time, not one per frame, and its bounds follow the mix.
    #[test]
    fn skinned_blend_shapes_keep_one_mix() {
        struct Face;
        impl AssetSource for Face {
            fn load_model(&self, _: &str) -> Result<umbara_assets::ModelData, String> {
                let base = MeshData::new(
                    vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                    None,
                    None,
                    vec![0, 1, 2],
                )
                .with_skin(Some(vec![[0; 4]; 3]), Some(vec![[1.0, 0.0, 0.0, 0.0]; 3]))
                .with_morphs(
                    vec![umbara_assets::mesh::MorphTarget {
                        name: "Up".into(),
                        positions: vec![[0.0; 3], [0.0; 3], [0.0, 2.0, 0.0]],
                        normals: Vec::new(),
                    }],
                    Vec::new(),
                );
                Ok(umbara_assets::ModelData {
                    meshes: vec![umbara_assets::ModelMesh {
                        name: "Face".into(),
                        data: Arc::new(base),
                        color: [1.0; 4],
                        texture: None,
                        material: Default::default(),
                    }],
                    skins: vec![umbara_assets::import::ModelSkin {
                        name: "Skin".into(),
                        joints: vec![0],
                        inverse_bind: vec![Mat4::IDENTITY],
                    }],
                    ..Default::default()
                })
            }
            fn load_image(&self, g: &str) -> Result<ImageData, String> {
                Err(g.to_owned())
            }
            fn load_material(&self, g: &str) -> Result<MaterialData, String> {
                Err(g.to_owned())
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                Default::default()
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                Err(g.to_owned())
            }
        }
        let mut scene = Scene::default_3d("t");
        let face = scene.spawn("Face", None);
        scene.spawn("Bone", Some(face));
        scene.insert(face, MeshRenderer::with_mesh("face#m0"));
        scene.insert(
            face,
            umbara_scene::components::Skin {
                skin: umbara_scene::components::SkinRef::new("face#s0"),
                bones: vec!["Bone".into()],
                ..Default::default()
            },
        );
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        for i in 1..=40 {
            let w = i as f32 / 40.0;
            scene.insert(
                face,
                umbara_scene::components::BlendShapes { weights: vec![w] },
            );
            let cams = cameras(
                &scene,
                &Face,
                &mut cache,
                &mut state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            let skin = cams
                .iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(face))
                .and_then(|i| i.skin.clone());
            let Some(skin) = skin else {
                unreachable!("the face is drawn skinned")
            };
            assert!(
                (skin.max.y - (1.0 + 2.0 * w)).abs() < 1e-4,
                "its bounds follow the mix: {} at {w}",
                skin.max.y
            );
        }
        assert!(
            state.joint_bounds.len() <= 1,
            "{}",
            state.joint_bounds.len()
        );
        assert_eq!(state.morph_joints.len(), 1);
        assert_eq!(state.morphed.len(), 1);
    }

    /// Static batches and resolved renderers hold while generated assets they never read
    /// change (a 3D text's, a script's), and a static 3D text doesn't make them again each
    /// frame; what does read a generated mesh is made again when it changes.
    #[test]
    fn unrelated_generated_assets_leave_batches_and_renderers_be() {
        use umbara_assets::generated;
        use umbara_scene::components::{StaticFlags, Text3D};
        let mut scene = Scene::default_3d("t");
        let Some(cube) = scene.find("Cube") else {
            unreachable!("the default scene has a cube")
        };
        let other = scene.spawn("Other", None);
        scene.insert(other, MeshRenderer::with_mesh("builtin:cube"));
        let mut t = scene.transform(other);
        t.position.x = 2.0;
        scene.set_transform(other, t);
        let all = StaticFlags {
            batching: true,
            ..StaticFlags::default()
        };
        scene.set_statics(cube, all);
        scene.set_statics(other, all);
        // A static 3D text: not batched, drawn alone.
        let text = scene.spawn("Text", None);
        scene.insert(
            text,
            Text3D {
                text: "12".into(),
                ..Text3D::default()
            },
        );
        scene.set_statics(text, all);
        // Drawn with a generated mesh, not static.
        let made = generated::new_name("mesh");
        let tri = |y: f32| {
            MeshData::new(
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, y, 0.0]],
                None,
                None,
                vec![0, 1, 2],
            )
        };
        generated::set_mesh(&made, tri(1.0));
        let custom = scene.spawn("Made", None);
        scene.insert(custom, MeshRenderer::with_mesh(&made));
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        state.set_static_batching(true);
        let mut draw = |scene: &Scene, state: &mut FrameState| {
            let cams = cameras(
                scene,
                &src,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            cams.into_iter().flat_map(|c| c.items).collect::<Vec<_>>()
        };
        // The batch's mesh, by address (its key stays when it's made again).
        let batch = |items: &[DrawItem]| {
            items
                .iter()
                .find(|i| i.mesh_key.starts_with("static-batch:"))
                .map(|i| Arc::as_ptr(&i.mesh) as usize)
        };
        let of =
            |items: &[DrawItem], e: Entity| items.iter().find(|i| i.id == entity_id(e)).cloned();
        draw(&scene, &mut state);
        let items = draw(&scene, &mut state);
        let first = batch(&items);
        assert!(first.is_some(), "the two cubes batched");
        let Some(made_item) = of(&items, custom) else {
            unreachable!("the generated mesh is drawn")
        };
        assert_eq!(made_item.mesh.positions[2][1], 1.0);
        let made_material = made_item.material.clone();
        // Steady, with a static 3D text: the same batch.
        let items = draw(&scene, &mut state);
        assert_eq!(
            batch(&items),
            first,
            "a static 3D text doesn't make them again"
        );
        // Generated assets they never read change (the text, a script's mesh).
        let mut t = scene.get::<Text3D>(text).unwrap_or_default();
        t.text = "13".into();
        scene.insert(text, t);
        generated::set_mesh(&generated::new_name("mesh"), tri(3.0));
        let items = draw(&scene, &mut state);
        assert_eq!(batch(&items), first, "the batch holds");
        let Some(again) = of(&items, custom) else {
            unreachable!("still drawn")
        };
        assert!(
            Arc::ptr_eq(&again.material, &made_material),
            "its renderer holds"
        );
        // Its own generated mesh changes: drawn as it is now.
        generated::set_mesh(&made, tri(2.0));
        let items = draw(&scene, &mut state);
        assert_eq!(batch(&items), first);
        let Some(changed) = of(&items, custom) else {
            unreachable!("still drawn")
        };
        assert_eq!(changed.mesh.positions[2][1], 2.0);
        generated::remove(&made);
    }

    /// Static batching: entities marked for it are drawn merged, one batch per material and
    /// cell, and the batch is made again when one of them changes; off, each is drawn alone.
    #[test]
    fn static_entities_are_drawn_batched() {
        use umbara_scene::components::StaticFlags;
        let mut scene = Scene::default_3d("t");
        let Some(cube) = scene.find("Cube") else {
            unreachable!("the default scene has a cube")
        };
        let mut cubes = vec![cube];
        for i in 1..4 {
            let c = scene.spawn(&format!("Cube {i}"), None);
            scene.insert(c, MeshRenderer::with_mesh("builtin:cube"));
            let mut t = scene.transform(c);
            t.position = Vec3::new(i as f32 * 1.5, 0.0, 0.0);
            scene.set_transform(c, t);
            cubes.push(c);
        }
        let batching = StaticFlags {
            batching: true,
            ..StaticFlags::default()
        };
        for &c in &cubes {
            scene.set_statics(c, batching);
        }
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut draw = |scene: &Scene, state: &mut FrameState| {
            let cams = cameras(
                scene,
                &src,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            cams.into_iter().flat_map(|c| c.items).collect::<Vec<_>>()
        };
        let alone = |items: &[DrawItem]| {
            items
                .iter()
                .filter(|i| cubes.iter().any(|&c| i.id == entity_id(c)))
                .count()
        };
        let batch_vertices = |items: &[DrawItem]| {
            items
                .iter()
                .filter(|i| i.mesh_key.starts_with("static-batch:"))
                .map(|i| i.mesh.positions.len())
                .collect::<Vec<_>>()
        };
        // Editing: each alone.
        let items = draw(&scene, &mut state);
        assert_eq!(alone(&items), 4);
        assert!(batch_vertices(&items).is_empty());
        // Playing: one batch of the four (a cube has 24 vertices).
        state.set_static_batching(true);
        let items = draw(&scene, &mut state);
        assert_eq!(alone(&items), 0);
        assert_eq!(batch_vertices(&items), vec![96]);
        assert_eq!(state.static_batches(), (1, 4));
        // Steady: the same batch.
        let again = draw(&scene, &mut state);
        let mesh = |items: &[DrawItem]| {
            items
                .iter()
                .find(|i| i.mesh_key.starts_with("static-batch:"))
                .map(|i| i.mesh.clone())
        };
        let (Some(a), Some(b)) = (mesh(&again), mesh(&items)) else {
            unreachable!("batched")
        };
        assert!(Arc::ptr_eq(&a, &b), "not made again");
        // One switched off: the batch made again without it.
        scene.set_active(cubes[3], false);
        let items = draw(&scene, &mut state);
        assert_eq!(batch_vertices(&items), vec![72]);
        // One moved: made again without it, drawn alone where it is now.
        let mut t = scene.transform(cubes[1]);
        t.position.y = 5.0;
        scene.set_transform(cubes[1], t);
        let items = draw(&scene, &mut state);
        assert_eq!(batch_vertices(&items), vec![48]);
        assert_eq!(alone(&items), 1);
        let moved = items.iter().find(|i| i.id == entity_id(cubes[1]));
        assert!(
            moved.is_some_and(|i| i.model.w_axis.y == 5.0),
            "{:?}",
            moved.map(|i| i.model)
        );
        // One no longer marked: drawn alone, out of the batch.
        scene.set_statics(cubes[2], StaticFlags::default());
        draw(&scene, &mut state);
        let items = draw(&scene, &mut state);
        assert_eq!(alone(&items), 2);
        assert_eq!(batch_vertices(&items), vec![24]);
        // The shaders' globals: still batched, the batch made again with them.
        let smoothness = |items: &[DrawItem]| {
            items
                .iter()
                .find(|i| i.mesh_key.starts_with("static-batch:"))
                .map(|i| i.material.smoothness)
        };
        scene
            .shader_globals
            .insert("smoothness".into(), umbara_scene::ShaderValue::Number(0.9));
        let items = draw(&scene, &mut state);
        assert_eq!(batch_vertices(&items), vec![24]);
        assert!(smoothness(&items).is_some_and(|s| (s - 0.9).abs() < 1e-6));
        // A global no material has (a time of day a script sets each frame): made again
        // once for the new name, then kept as it changes (it was merged again each frame,
        // every renderer resolved again).
        let set_time = |scene: &mut Scene, t: f32| {
            scene
                .shader_globals
                .insert("time_of_day".into(), umbara_scene::ShaderValue::Number(t));
        };
        set_time(&mut scene, 0.0);
        let items = draw(&scene, &mut state);
        for t in 1..4 {
            set_time(&mut scene, t as f32);
            let again = draw(&scene, &mut state);
            let (Some(a), Some(b)) = (mesh(&again), mesh(&items)) else {
                unreachable!("batched")
            };
            assert!(
                Arc::ptr_eq(&a, &b),
                "not made again for a global it doesn't take"
            );
        }
        // One it takes, changed: made again with it.
        scene
            .shader_globals
            .insert("smoothness".into(), umbara_scene::ShaderValue::Number(0.5));
        let items = draw(&scene, &mut state);
        assert!(smoothness(&items).is_some_and(|s| (s - 0.5).abs() < 1e-6));
        // Values of its own: out of the batch, drawn alone with them.
        let mut own = umbara_scene::MaterialOverrides::default();
        own.0
            .insert("smoothness".into(), umbara_scene::ShaderValue::Number(0.2));
        scene.insert(cubes[0], own);
        draw(&scene, &mut state);
        let items = draw(&scene, &mut state);
        assert_eq!(alone(&items), 3);
        assert!(batch_vertices(&items).is_empty());
        let own = items
            .iter()
            .find(|i| i.id == entity_id(cubes[0]))
            .map(|i| i.material.smoothness);
        assert!(own.is_some_and(|s| (s - 0.2).abs() < 1e-6), "{own:?}");
    }

    /// A camera cuts where another drew last frame, where none did, and where it jumped; not
    /// as it goes on.
    #[test]
    fn cameras_cut_where_another_drew_or_they_jumped() {
        let mut scene = Scene::new("t");
        let (a, b) = (scene.spawn("A", None), scene.spawn("B", None));
        let draw = |e: Entity, x: f32| CameraDraw {
            view: View::new(
                Mat4::from_translation(Vec3::new(-x, 0.0, 0.0)),
                Mat4::IDENTITY,
                false,
                0.1,
                100.0,
            ),
            items: Vec::new(),
            resident: Vec::new(),
            rect: [0.0, 0.0, 1.0, 1.0],
            texture: None,
            entity: e,
        };
        let mut last = HashMap::new();
        let mut cut = |e: Entity, x: f32| {
            let mut cams = [draw(e, x)];
            cuts(&mut cams, &mut last);
            cams[0].view.cut
        };
        assert!(cut(a, 0.0), "none drew there");
        assert!(!cut(a, 1.0), "a step");
        assert!(cut(a, 40.0), "a jump");
        assert!(cut(b, 40.0), "another camera");
        assert!(!cut(b, 40.5), "going on");
    }

    /// The next scene's static geometry is batched (its entities have the last one's numbers:
    /// those that moved in it were left out).
    #[test]
    fn the_next_scenes_statics_are_batched() {
        use umbara_scene::components::StaticFlags;
        // Its entities have the last one's numbers: the same scene elsewhere.
        let level = |x: f32| {
            let mut scene = Scene::default_3d("t");
            let mut cubes = Vec::new();
            for i in 0..6 {
                let c = scene.spawn(&format!("Cube {i}"), None);
                scene.insert(c, MeshRenderer::with_mesh("builtin:cube"));
                scene.set_transform(
                    c,
                    Transform::from_position(Vec3::new(x + i as f32, 0.0, 0.0)),
                );
                scene.set_statics(
                    c,
                    StaticFlags {
                        batching: true,
                        ..StaticFlags::default()
                    },
                );
                cubes.push(c);
            }
            (scene, cubes)
        };
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        state.set_static_batching(true);
        let mut draw = |scene: &Scene, state: &mut FrameState| {
            cameras(
                scene,
                &NoAssets,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            )
            .into_iter()
            .flat_map(|c| c.items)
            .collect::<Vec<_>>()
        };
        let (first, before) = level(0.0);
        draw(&first, &mut state);
        state.reset();
        let (next, cubes) = level(2.0);
        assert_eq!(cubes, before, "the same numbers");
        let items = draw(&next, &mut state);
        let items = draw(&next, &mut state)
            .into_iter()
            .chain(items)
            .collect::<Vec<_>>();
        let alone: Vec<_> = cubes
            .iter()
            .filter(|&&e| items.iter().any(|i| i.id == entity_id(e)))
            .collect();
        assert!(alone.is_empty(), "drawn alone: {alone:?}");
    }

    /// Static entities under something that moves (a rig a timeline plays): the batch is
    /// made once more without them, then holds while they go on moving, drawn alone; made
    /// again (one switched off), it keeps its key, so the GPU writes it where the old one was.
    #[test]
    fn statics_that_move_leave_their_batch_once() {
        use umbara_scene::components::StaticFlags;
        let mut scene = Scene::default_3d("t");
        let rig = scene.spawn("Rig", None);
        let batching = StaticFlags {
            batching: true,
            ..StaticFlags::default()
        };
        let mut still = Vec::new();
        let mut moving = Vec::new();
        for i in 0..6 {
            let parent = (i % 2 == 0).then_some(rig);
            let c = scene.spawn(&format!("Cube {i}"), parent);
            scene.insert(c, MeshRenderer::with_mesh("builtin:cube"));
            scene.set_transform(c, Transform::from_position(Vec3::new(i as f32, 0.0, 0.0)));
            scene.set_statics(c, batching);
            if parent.is_some() {
                moving.push(c);
            } else {
                still.push(c);
            }
        }
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        state.set_static_batching(true);
        let mut draw = |scene: &Scene, state: &mut FrameState| {
            let cams = cameras(
                scene,
                &src,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            cams.into_iter().flat_map(|c| c.items).collect::<Vec<_>>()
        };
        let batched = |items: &[DrawItem]| {
            items
                .iter()
                .filter(|i| i.mesh_key.starts_with("static-batch:"))
                .map(|i| (i.mesh_key.clone(), i.mesh.clone()))
                .collect::<Vec<_>>()
        };
        let alone = |items: &[DrawItem], of: &[Entity]| {
            of.iter()
                .filter(|&&e| items.iter().any(|i| i.id == entity_id(e)))
                .count()
        };
        // Still: the six merged.
        let items = draw(&scene, &mut state);
        assert_eq!(alone(&items, &moving), 0);
        assert_eq!(state.static_batches().1, 6);
        // The rig moves, frame after frame.
        let mut first: Option<Arc<MeshData>> = None;
        for frame in 1..6 {
            scene.set_transform(rig, Transform::from_position(Vec3::Y * frame as f32));
            let items = draw(&scene, &mut state);
            assert_eq!(alone(&items, &moving), 3, "frame {frame}");
            assert_eq!(alone(&items, &still), 0, "frame {frame}");
            assert_eq!(state.static_batches().1, 3, "frame {frame}");
            let b = batched(&items);
            assert_eq!(b.len(), 1);
            match &first {
                None => first = Some(b[0].1.clone()),
                Some(f) => assert!(Arc::ptr_eq(f, &b[0].1), "made again on frame {frame}"),
            }
            let top = items
                .iter()
                .filter(|i| moving.iter().any(|&e| i.id == entity_id(e)))
                .map(|i| i.model.w_axis.y)
                .fold(f32::MIN, f32::max);
            assert_eq!(top, frame as f32, "where the rig has them");
        }
        // Made again (one switched off): under the same key, the mesh a new one.
        let key = batched(&draw(&scene, &mut state))[0].0.clone();
        scene.set_active(still[0], false);
        let b = batched(&draw(&scene, &mut state));
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].0, key);
        assert!(first.is_some_and(|f| !Arc::ptr_eq(&f, &b[0].1)));
        assert_eq!(state.static_batches().1, 2);
    }

    /// What's inside a baked light probe group takes its light from the probes round it,
    /// moving as it moves; out of the box, or with the group not baked, the sky's.
    #[test]
    fn objects_among_light_probes_are_lit_by_them() {
        use umbara_scene::components::{LightProbeGroup, PROBE_SH};
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let at = scene.global_matrix(cube).transform_point3(Vec3::ZERO);
        let group = scene.spawn("Probes", None);
        scene.set_transform(group, Transform::from_position(at));
        let mut g = LightProbeGroup {
            size: Vec3::splat(4.0),
            spacing: 4.0,
            ..Default::default()
        };
        scene.insert(group, g.clone());
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut light = |scene: &Scene| {
            let cams = cameras(
                scene,
                &src,
                &mut cache,
                &mut state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            cams.iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(cube))
                .map(|i| i.light.clone())
        };
        assert_eq!(light(&scene), Some(None), "not baked: the sky's");
        // Baked: each probe's first colour its height.
        g.baked = (0..8 * PROBE_SH)
            .map(|k| {
                if k % PROBE_SH == 0 {
                    g.probe_position(k / PROBE_SH).y + 2.0
                } else {
                    0.0
                }
            })
            .collect();
        g.baked_grid = g.grid();
        scene.insert(group, g);
        let first = |l: Option<Option<Arc<[f32; PROBE_SH]>>>| l.flatten().map(|s| s[0]);
        let mid = first(light(&scene));
        assert!(mid.is_some_and(|v| (v - 2.0).abs() < 1e-4), "{mid:?}");
        let mut t = scene.transform(cube);
        t.position.y += 1.0;
        scene.set_transform(cube, t);
        let higher = first(light(&scene));
        assert!(higher.is_some_and(|v| (v - 3.0).abs() < 1e-4), "{higher:?}");
        t.position.y += 5.0;
        scene.set_transform(cube, t);
        assert_eq!(light(&scene), Some(None), "out of the box");
    }

    /// A renderer with a probe anchor reads its light probes (and reflection probes) at the
    /// anchor, wherever it is itself; the anchor gone, at its own centre again.
    #[test]
    fn probe_anchors_light_renderers_as_if_they_stood_there() {
        use umbara_scene::components::{EntityId, LightProbeGroup, PROBE_SH};
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let at = scene.global_matrix(cube).transform_point3(Vec3::ZERO);
        let group = scene.spawn("Probes", None);
        scene.set_transform(group, Transform::from_position(at));
        let mut g = LightProbeGroup {
            size: Vec3::splat(4.0),
            spacing: 4.0,
            ..Default::default()
        };
        g.baked = (0..8 * PROBE_SH)
            .map(|k| {
                if k % PROBE_SH == 0 {
                    g.probe_position(k / PROBE_SH).y + 2.0
                } else {
                    0.0
                }
            })
            .collect();
        g.baked_grid = g.grid();
        scene.insert(group, g);
        // Far out of the box, its anchor inside it, a metre up.
        let mut t = scene.transform(cube);
        t.position.x += 50.0;
        scene.set_transform(cube, t);
        let anchor = scene.spawn("Anchor", None);
        let anchored = at + Vec3::Y;
        scene.set_transform(anchor, Transform::from_position(anchored));
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut item = |scene: &Scene| {
            let cams = cameras(
                scene,
                &src,
                &mut cache,
                &mut state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            // Moved out of view, the cube is kept ready rather than drawn: lit all the same.
            cams.iter()
                .flat_map(|c| c.items.iter().chain(&c.resident))
                .find(|i| i.id == entity_id(cube))
                .map(|i| (i.light.as_ref().map(|l| l[0]), i.probe_anchor))
        };
        assert_eq!(
            item(&scene),
            Some((None, None)),
            "out of the box: the sky's"
        );
        let mut mr = scene.get::<MeshRenderer>(cube).unwrap_or_default();
        mr.probe_anchor = scene.id(anchor);
        scene.insert(cube, mr.clone());
        let drawn = item(&scene);
        assert!(drawn.is_some(), "the cube wasn't drawn");
        let (light, at_anchor) = drawn.unwrap_or((None, None));
        assert!(light.is_some_and(|v| (v - 3.0).abs() < 1e-4), "{light:?}");
        assert!(
            at_anchor.is_some_and(|p| p.distance(anchored) < 1e-4),
            "{at_anchor:?}"
        );
        // Drawn again from what was resolved: still anchored.
        assert_eq!(item(&scene).map(|(_, a)| a.is_some()), Some(true));
        scene.despawn(anchor);
        assert_eq!(item(&scene), Some((None, None)), "the anchor gone");
        mr.probe_anchor = EntityId(0);
        scene.insert(cube, mr);
        assert_eq!(item(&scene), Some((None, None)));
    }

    /// What's marked Static Lightmap with a place in the scene's bake is drawn with it: its
    /// place, its mesh unwrapped (it had no lightmap coordinates), no light probes; the
    /// view carries the image. Not marked: as before.
    #[test]
    fn lightmapped_objects_take_their_place_in_the_bake() {
        use umbara_scene::components::StaticFlags;
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        scene.settings.lightmaps.data = umbara_scene::components::LightmapRef::new("lm");
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut draw = |scene: &Scene, state: &mut FrameState| {
            let cams = cameras(
                scene,
                &src,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            let item = cams
                .iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(cube))
                .cloned();
            (
                item,
                cams.first().is_some_and(|c| c.view.lightmap.is_some()),
            )
        };
        // Read once (nothing there), then a bake as if read.
        draw(&scene, &mut state);
        let rect = [0.5, 0.5, 0.25, 0.0];
        state.lightmap = Some(BakedLightmap {
            guid: "lm".to_owned(),
            texture: Some(Texture {
                key: "lightmap:lm".to_owned(),
                image: Arc::new(ImageData::default()),
                import: Default::default(),
            }),
            rects: [(scene.id(cube).0, rect)].into_iter().collect(),
        });
        let (item, shown) = draw(&scene, &mut state);
        assert!(shown);
        assert_eq!(item.and_then(|i| i.lightmap), None, "not marked");
        scene.set_statics(
            cube,
            StaticFlags {
                lightmap: true,
                ..Default::default()
            },
        );
        let (item, _) = draw(&scene, &mut state);
        let Some(item) = item else {
            unreachable!("drawn")
        };
        assert_eq!(item.lightmap, Some(rect));
        assert!(item.mesh_key.ends_with("@lightmap"));
        assert!(umbara_assets::lightmap::has_lightmap_uvs(&item.mesh));
    }

    /// A realtime light probe group asks for its probes to be traced, where they are, and
    /// lights what's inside it with what came back.
    #[test]
    fn realtime_light_probe_groups_light_with_what_was_traced() {
        use umbara_scene::components::{LightProbeGroup, LightProbeMode, PROBE_SH};
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let at = scene.global_matrix(cube).transform_point3(Vec3::ZERO);
        let group = scene.spawn("Probes", None);
        scene.set_transform(group, Transform::from_position(at));
        let g = LightProbeGroup {
            mode: LightProbeMode::Realtime,
            size: Vec3::splat(4.0),
            spacing: 4.0,
            ..Default::default()
        };
        scene.insert(group, g);
        let pass = scene.world_pass();
        let asked = gi_requests(&scene, &pass);
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].positions.len(), 8);
        assert!(asked[0].positions[0].distance(at + Vec3::splat(-2.0)) < 1e-4);
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut draw = |scene: &Scene, state: &mut FrameState| {
            let cams = cameras(
                scene,
                &src,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            assert!(
                !cams.is_empty() && cams[0].view.gi.len() == 1,
                "asked for with the frame"
            );
            cams.iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(cube))
                .and_then(|i| i.light.clone())
        };
        assert!(draw(&scene, &mut state).is_none(), "nothing back yet");
        state
            .gi
            .insert(group.to_bits().get(), vec![0.5; 8 * PROBE_SH]);
        let lit = draw(&scene, &mut state);
        assert!(lit.is_some_and(|l| (l[0] - 0.5).abs() < 1e-5));
    }

    /// A mesh renderer is resolved once and drawn again as it was, where it is now; a change
    /// to the component is seen at once, even made in place.
    #[test]
    fn renderers_are_drawn_again_as_resolved_until_they_change() {
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut draw = |scene: &Scene, state: &mut FrameState| {
            let cams = cameras(
                scene,
                &src,
                &mut cache,
                state,
                &GraphicsSettings::default(),
                FrameInput {
                    size: [64, 64],
                    dt: 0.1,
                },
                &|_| false,
            );
            cams.iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(cube))
                .cloned()
        };
        let Some(a) = draw(&scene, &mut state) else {
            unreachable!("the cube is drawn")
        };
        assert!(state.renderers.contains_key(&cube));
        // Moved: drawn where it is, from what was resolved.
        let mut t = scene.transform(cube);
        t.position += Vec3::X;
        scene.set_transform(cube, t);
        let Some(b) = draw(&scene, &mut state) else {
            unreachable!("the cube is drawn")
        };
        assert!(Arc::ptr_eq(&a.material, &b.material) && Arc::ptr_eq(&a.mesh_key, &b.mesh_key));
        assert!((b.model.w_axis.x - a.model.w_axis.x - 1.0).abs() < 1e-5);
        assert_eq!(b.prev_model, a.model, "it was where it was");
        // Its colour changed in place: drawn in it.
        if let Ok(mut mr) = scene.world().get::<&mut MeshRenderer>(cube) {
            mr.color = Color::rgb(1.0, 0.0, 0.0);
        }
        let Some(c) = draw(&scene, &mut state) else {
            unreachable!("the cube is drawn")
        };
        assert!(c.tint[0] > 0.9 && c.tint[1] < 0.01, "{:?}", c.tint);
        // Off: not drawn, and forgotten.
        if let Ok(mut mr) = scene.world().get::<&mut MeshRenderer>(cube) {
            mr.enabled = false;
        }
        assert!(draw(&scene, &mut state).is_none());
        assert!(!state.renderers.contains_key(&cube));
    }

    /// Standard's switches in a project's shader: off in its material, off in what's drawn;
    /// on where the material leaves them.
    #[test]
    fn project_shaders_take_standards_switches() {
        struct Glow;
        impl AssetSource for Glow {
            fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
                Err(g.to_owned())
            }
            fn load_image(&self, g: &str) -> Result<ImageData, String> {
                Err(g.to_owned())
            }
            fn load_material(&self, g: &str) -> Result<MaterialData, String> {
                Err(g.to_owned())
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                Default::default()
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                match g {
                    "glow" => Ok("shader \"Glow\" {}
fn surface(in: SurfaceInput) -> Surface {
                                      return default_surface();
}
"
                    .to_owned()),
                    _ => Err(g.to_owned()),
                }
            }
        }
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut data = MaterialData {
            shader: "glow".into(),
            ..Default::default()
        };
        let m = material(&Glow, &mut cache, &mut state, &data);
        assert!(m.custom.is_some(), "the project's shader");
        assert!(m.specular_highlights && m.reflections, "on by default");
        data.set("specular_highlights", PropertyValue::Bool(false));
        let m = material(&Glow, &mut cache, &mut state, &data);
        assert!(!m.specular_highlights && m.reflections);
        data.set("reflections", PropertyValue::Bool(false));
        let m = material(&Glow, &mut cache, &mut state, &data);
        assert!(!m.reflections);
        // Standard's vertex colours: on unless its material turns them off.
        let mut standard = MaterialData {
            shader: umbara_assets::shader::STANDARD.into(),
            ..Default::default()
        };
        assert!(material(&Glow, &mut cache, &mut state, &standard).vertex_colors);
        standard.set("vertex_colors", PropertyValue::Bool(false));
        assert!(!material(&Glow, &mut cache, &mut state, &standard).vertex_colors);
        // Back faces lit as the front: only for a double-sided surface (a one-sided one has
        // none to light).
        standard.back_faces = umbara_assets::BackFaces::Same;
        assert!(!material(&Glow, &mut cache, &mut state, &standard).same_back_faces);
        standard.double_sided = true;
        assert!(material(&Glow, &mut cache, &mut state, &standard).same_back_faces);
        // Subsurface: off unless the material turns it on; its colour linear.
        assert!(
            material(&Glow, &mut cache, &mut state, &standard)
                .subsurface
                .is_none()
        );
        standard.set("subsurface", PropertyValue::Bool(true));
        standard.set(
            "subsurface_color",
            PropertyValue::Color([1.0, 0.5, 0.0, 1.0]),
        );
        standard.set("thickness", PropertyValue::Float(0.25));
        let Some(s) = material(&Glow, &mut cache, &mut state, &standard).subsurface else {
            unreachable!("on")
        };
        assert_eq!(s.color[0], 1.0);
        assert!((s.color[1] - 0.214).abs() < 0.01, "linear: {}", s.color[1]);
        assert_eq!((s.spread, s.thickness), (0.5, 0.25));
        // The layers: off unless their toggles are on; values clamped, colours linear,
        // rotation in radians. A project shader's material has none.
        assert_eq!(
            material(&Glow, &mut cache, &mut state, &standard).layers,
            umbara_render::Layers::default()
        );
        for (name, value) in [
            ("clearcoat", PropertyValue::Bool(true)),
            ("clearcoat_smoothness", PropertyValue::Float(1.5)),
            ("sheen", PropertyValue::Bool(true)),
            ("sheen_color", PropertyValue::Color([1.0, 0.5, 0.0, 1.0])),
            ("anisotropy", PropertyValue::Bool(true)),
            ("anisotropy_rotation", PropertyValue::Float(90.0)),
            ("transmission", PropertyValue::Bool(true)),
            ("transmission_thickness", PropertyValue::Float(0.2)),
            ("specular", PropertyValue::Bool(true)),
            ("specular_strength", PropertyValue::Float(0.5)),
            ("ior", PropertyValue::Float(1.33)),
        ] {
            standard.set(name, value);
        }
        let m = material(&Glow, &mut cache, &mut state, &standard);
        let l = m.layers;
        let (Some(c), Some(s), Some(a), Some(t), Some(sp)) = (
            l.clearcoat,
            l.sheen,
            l.anisotropy,
            l.transmission,
            l.specular,
        ) else {
            unreachable!("all on: {l:?}")
        };
        assert_eq!((c.strength, c.smoothness), (1.0, 1.0));
        assert!((s.color[1] - 0.214).abs() < 0.01 && s.roughness == 0.5);
        assert!((a.rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        assert_eq!(
            (t.amount, t.thickness, t.attenuation_color),
            (1.0, 0.2, [1.0; 3])
        );
        assert_eq!((sp.strength, l.ior), (0.5, 1.33));
        assert!(
            m.transmits() && m.blended(),
            "glass is drawn after the opaque scene"
        );
        data.set("clearcoat", PropertyValue::Bool(true));
        let custom = material(&Glow, &mut cache, &mut state, &data);
        assert!(custom.layers.clearcoat.is_none() && !custom.transmits());
    }

    /// A mesh renderer's material is resolved once: a steady frame reads no asset, and a
    /// changed material is resolved again once the cache forgets it.
    #[test]
    fn materials_are_resolved_once_until_their_assets_change() {
        struct Red(std::cell::Cell<f32>);
        impl AssetSource for Red {
            fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
                Err(g.to_owned())
            }
            fn load_image(&self, g: &str) -> Result<ImageData, String> {
                Err(g.to_owned())
            }
            fn load_material(&self, _: &str) -> Result<MaterialData, String> {
                let mut m = MaterialData::default();
                m.set(
                    "base_color",
                    PropertyValue::Color([self.0.get(), 0.0, 0.0, 1.0]),
                );
                Ok(m)
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                Default::default()
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                Err(g.to_owned())
            }
        }
        let scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        if let Ok(mut mr) = scene.world().get::<&mut MeshRenderer>(cube) {
            mr.material = umbara_scene::components::MaterialRef::new("red");
        }
        let src = Red(std::cell::Cell::new(1.0));
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut draw = |cache: &mut AssetCache| {
            let input = FrameInput {
                size: [64, 64],
                dt: 0.1,
            };
            let cams = cameras(
                &scene,
                &src,
                cache,
                &mut state,
                &GraphicsSettings::default(),
                input,
                &|_| false,
            );
            let item = cams
                .iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(cube))
                .map(|i| i.material.clone());
            let Some(m) = item else {
                unreachable!("the cube is drawn")
            };
            m
        };
        let first = draw(&mut cache);
        assert!(first.base_color[0] > 0.9);
        let generation = cache.generation();
        let again = draw(&mut cache);
        assert!(Arc::ptr_eq(&first, &again));
        assert_eq!(
            cache.generation(),
            generation,
            "a steady frame reads nothing"
        );
        src.0.set(0.5);
        assert!(
            Arc::ptr_eq(&first, &draw(&mut cache)),
            "until the cache forgets it"
        );
        cache.invalidate(&["red".to_owned()]);
        let changed = draw(&mut cache);
        assert!(changed.base_color[0] < 0.5, "{:?}", changed.base_color);
    }

    #[test]
    fn renderers_take_their_own_values_and_the_shaders_globals() {
        use umbara_scene::{MaterialOverrides, ShaderValue};
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut draw = |scene: &Scene, cache: &mut AssetCache| {
            let input = FrameInput {
                size: [64, 64],
                dt: 0.1,
            };
            let cams = cameras(
                scene,
                &src,
                cache,
                &mut state,
                &GraphicsSettings::default(),
                input,
                &|_| false,
            );
            let item = cams
                .iter()
                .flat_map(|c| &c.items)
                .find(|i| i.id == entity_id(cube))
                .map(|i| i.material.clone());
            let Some(m) = item else {
                unreachable!("the cube is drawn")
            };
            m
        };
        let plain = draw(&scene, &mut cache);
        // Every material without its own smoothness takes the global one.
        scene
            .shader_globals
            .insert("smoothness".into(), ShaderValue::Number(0.9));
        let global = draw(&scene, &mut cache);
        assert!(
            (global.smoothness - 0.9).abs() < 1e-6,
            "{}",
            global.smoothness
        );
        assert!(
            Arc::ptr_eq(&global, &draw(&scene, &mut cache)),
            "kept while the globals stay"
        );
        assert_eq!(global.base_color, plain.base_color);
        // The renderer's own values win, and a value of the wrong kind is left out.
        let mut own = MaterialOverrides::default();
        own.0.insert(
            "base_color".into(),
            ShaderValue::Color([1.0, 0.0, 0.0, 0.5]),
        );
        own.0.insert("smoothness".into(), ShaderValue::Number(0.2));
        own.0
            .insert("metallic".into(), ShaderValue::Texture("x".into()));
        scene.insert(cube, own);
        let m = draw(&scene, &mut cache);
        assert_eq!(m.base_color, [1.0, 0.0, 0.0, 0.5]);
        assert!((m.smoothness - 0.2).abs() < 1e-6);
        assert_eq!(m.metallic, plain.metallic);
        assert!(Arc::ptr_eq(&m, &draw(&scene, &mut cache)), "made once");
    }

    /// A ribbon's colours brighter than white glow (its intensity); one with a material of
    /// its own is tinted by them (vertex colours on, its glow too), its material made once.
    #[test]
    fn ribbons_glow_and_tint_their_own_materials() {
        use umbara_scene::lines::LineRenderer;
        let mut scene = Scene::default_3d("t");
        let line = scene.spawn("Neon", None);
        scene.insert(
            line,
            LineRenderer {
                intensity: 3.0,
                material: umbara_scene::components::MaterialRef::new("neon"),
                ..Default::default()
            },
        );
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut draw = || {
            ribbon_draws(
                &scene,
                &scene.world_pass(),
                &src,
                &mut cache,
                &mut state,
                Vec3::new(0.0, 1.0, 10.0),
                &|_| true,
            )
        };
        let first = draw();
        assert_eq!(first.len(), 1);
        let c = first[0].mesh.colors[0];
        assert!((c[0] - 3.0).abs() < 1e-4, "brighter than white: {c:?}");
        assert!(first[0].material.vertex_colors, "tinted by its colours");
        assert!(
            first[0].material.vertex_emission,
            "its glow too: an emissive material glows in the ribbon's colours"
        );
        let second = draw();
        assert!(
            Arc::ptr_eq(&first[0].material, &second[0].material),
            "the same material each frame"
        );
    }

    #[test]
    fn lines_and_trails_are_ribbons_facing_the_camera() {
        use umbara_scene::curves::{Curve, Gradient};
        use umbara_scene::lines::{LineRenderer, TrailPoints, TrailRenderer};
        let mut scene = Scene::default_3d("t");
        let line = scene.spawn("Laser", None);
        scene.set_transform(line, Transform::from_position(Vec3::new(0.0, 1.0, 0.0)));
        scene.insert(
            line,
            LineRenderer {
                points: vec![
                    Vec3::ZERO,
                    Vec3::new(1.0, 0.0, 0.0),
                    Vec3::new(2.0, 0.0, 0.0),
                ],
                width: 0.2,
                width_curve: Curve::linear(1.0, 0.0),
                color: Gradient::between(
                    umbara_scene::components::Color::rgb(1.0, 0.0, 0.0),
                    umbara_scene::components::Color::rgb(0.0, 0.0, 1.0),
                ),
                ..Default::default()
            },
        );
        let trail = scene.spawn("Comet", None);
        scene.insert(trail, TrailRenderer::default());
        scene.insert(
            trail,
            TrailPoints {
                points: vec![
                    (Vec3::new(0.0, 0.0, -2.0), 0.5),
                    (Vec3::new(0.0, 0.0, -3.0), 0.0),
                ],
            },
        );
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let eye = Vec3::new(1.0, 1.0, 10.0);
        let draws = ribbon_draws(
            &scene,
            &scene.world_pass(),
            &src,
            &mut cache,
            &mut state,
            eye,
            &|_| true,
        );
        assert_eq!(draws.len(), 2);
        let Some(laser) = draws.iter().find(|d| d.id == entity_id(line)) else {
            unreachable!("the line is drawn");
        };
        let m = &laser.mesh;
        assert_eq!(m.positions.len(), 6);
        assert_eq!(m.indices.len(), 12);
        // In the entity's space, moved up with it; across by its width, narrowing to nothing.
        let width = |i: usize| {
            Vec3::from_array(m.positions[i * 2]).distance(Vec3::from_array(m.positions[i * 2 + 1]))
        };
        assert!(
            (width(0) - 0.2).abs() < 1e-5 && width(2) < 1e-5,
            "{} {}",
            width(0),
            width(2)
        );
        assert!((m.positions[0][1] - 1.0).abs() < 0.11);
        // Facing the eye (seen from +Z, across is up and down).
        assert!(m.normals[0][2] > 0.9);
        assert!(m.colors[0][0] > 0.9 && m.colors[4][2] > 0.9, "red to blue");
        // The same again: the same mesh.
        let again = ribbon_draws(
            &scene,
            &scene.world_pass(),
            &src,
            &mut cache,
            &mut state,
            eye,
            &|_| true,
        );
        assert!(Arc::ptr_eq(&again[0].mesh, &draws[0].mesh));
        // The cameras draw them too.
        let input = FrameInput {
            size: [64, 64],
            dt: 0.1,
        };
        let cams = cameras(
            &scene,
            &src,
            &mut cache,
            &mut state,
            &GraphicsSettings::default(),
            input,
            &|_| false,
        );
        assert!(cams[0].items.iter().any(|i| i.id == entity_id(trail)));
        // A trail along its Z: flat on the ground (its Z turned up), whatever the eye.
        scene.set_transform(
            trail,
            Transform {
                rotation: glam::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                ..Transform::default()
            },
        );
        scene.insert(
            trail,
            TrailRenderer {
                alignment: umbara_scene::lines::LineAlignment::TransformZ,
                ..TrailRenderer::default()
            },
        );
        let draws = ribbon_draws(
            &scene,
            &scene.world_pass(),
            &src,
            &mut cache,
            &mut state,
            Vec3::new(5.0, 0.5, -2.5),
            &|_| true,
        );
        let Some(skid) = draws.iter().find(|d| d.id == entity_id(trail)) else {
            unreachable!("the trail is drawn");
        };
        let n = Vec3::from_array(skid.mesh.normals[0]);
        assert!(n.y.abs() > 0.99, "flat on the ground: {n}");
        assert!(
            skid.mesh.positions.iter().all(|v| v[1].abs() < 1e-4),
            "lying on it: {:?}",
            skid.mesh.positions
        );
    }

    /// After a scene change the next scene's entities, which take the last one's numbers,
    /// aren't taken for them: a realtime probe captures anew, its particles start anew.
    #[test]
    fn a_new_scene_keeps_nothing_of_the_last_ones_entities() {
        use umbara_scene::components::{ProbeMode, ProbeRefresh, ReflectionProbe};
        let mut scene = Scene::new("t");
        let e = scene.spawn("Probe", None);
        scene.insert(
            e,
            ReflectionProbe {
                mode: ProbeMode::Realtime,
                refresh: ProbeRefresh::OnStart,
                ..Default::default()
            },
        );
        scene.insert(e, umbara_scene::particles::ParticleSystem::default());
        umbara_scene::particles::step_all(&mut scene, 0.1, Vec3::ZERO);
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut keys = |state: &mut FrameState| {
            let probe = probes(&scene, &src, &mut cache, state)
                .first()
                .map(|p| p.key.clone());
            let pass = scene.world_pass();
            let particles: Vec<u64> =
                particle_draws(&scene, &pass, &src, &mut cache, state.epoch, &|_| true)
                    .iter()
                    .map(|d| d.id)
                    .collect();
            (probe, particles)
        };
        let before = keys(&mut state);
        assert_eq!(keys(&mut state), before, "the same while the scene is");
        state.gi.insert(1, vec![1.0]);
        state.reset();
        let after = keys(&mut state);
        assert!(before.0.is_some() && !before.1.is_empty());
        assert_ne!(after.0, before.0, "captured anew");
        assert_ne!(after.1, before.1, "particles anew");
        assert!(state.gi.is_empty());
    }

    /// Realtime probes go to the renderer to capture: once, every frame, or when scripts ask;
    /// a baked one that isn't baked goes nowhere.
    #[test]
    fn realtime_probes_capture_when_their_refresh_says() {
        use umbara_scene::components::{ProbeMode, ProbeRefresh, ProbeRenders, ReflectionProbe};
        let mut scene = Scene::new("t");
        let mut make = |name: &str, mode: ProbeMode, refresh: ProbeRefresh| {
            let e = scene.spawn(name, None);
            scene.insert(
                e,
                ReflectionProbe {
                    mode,
                    refresh,
                    blend_distance: 2.0,
                    culling_mask: !(1 << 8),
                    ..Default::default()
                },
            );
            e
        };
        make("Unbaked", ProbeMode::Baked, ProbeRefresh::OnStart);
        make("Once", ProbeMode::Realtime, ProbeRefresh::OnStart);
        make("Always", ProbeMode::Realtime, ProbeRefresh::EveryFrame);
        let asked = make("Asked", ProbeMode::Realtime, ProbeRefresh::ViaScripting);
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let mut numbers = |scene: &Scene| -> Vec<Option<u64>> {
            probes(scene, &src, &mut cache, &mut state)
                .iter()
                .map(|p| p.realtime)
                .collect()
        };
        let first = numbers(&scene);
        assert_eq!(first.len(), 3, "the unbaked one does nothing");
        let second = numbers(&scene);
        assert_eq!((first[0], second[0]), (Some(0), Some(0)), "once");
        assert_ne!(first[1], second[1], "every frame");
        assert_eq!(first[2], second[2]);
        scene.insert(asked, ProbeRenders(1));
        assert_ne!(numbers(&scene)[2], second[2], "asked again");
        assert!(
            probes(&scene, &src, &mut cache, &mut state)
                .iter()
                .all(|p| p.blend == 2.0 && p.culling_mask == !(1 << 8))
        );
    }

    #[test]
    fn the_camera_looks_at_the_scene() {
        let scene = Scene::default_3d("t");
        let cams = frame(&scene, &mut FrameState::default());
        let Some(cam) = cams.first() else {
            unreachable!("the default scene has a camera");
        };
        // The cube at the origin is in front of the camera, in the middle of the image.
        let c = cam.view.view_proj() * glam::Vec4::new(0.0, 0.5, 0.0, 1.0);
        let ndc = c.truncate() / c.w;
        assert!(
            c.w > 0.0 && ndc.x.abs() < 0.05 && ndc.y.abs() < 0.2,
            "{ndc}"
        );
        assert!(!cam.items.is_empty() && !cam.view.lights.is_empty());
        assert!(frame(&Scene::new("empty"), &mut FrameState::default()).is_empty());
    }

    /// A camera is given what it can show: what's in its view, and what casts a shadow it
    /// may show (above it, the sun straight overhead); not what's far off to its side. With
    /// the sun's shadows off, nor what only casts.
    #[test]
    fn cameras_are_given_what_they_can_show() {
        use umbara_scene::components::{Light, ShadowType};
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let Some(mr) = scene.get::<MeshRenderer>(cube) else {
            unreachable!()
        };
        let Some(sun) = scene
            .walk()
            .into_iter()
            .find(|&e| scene.get::<Light>(e).is_some())
        else {
            unreachable!("the default scene has a sun")
        };
        // Shining straight down.
        scene.set_transform(
            sun,
            Transform {
                rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
                ..scene.transform(sun)
            },
        );
        let place = |scene: &mut Scene, name: &str, at: Vec3| {
            let e = scene.spawn(name, None);
            scene.set_transform(e, Transform::from_position(at));
            scene.insert(e, mr.clone());
            entity_id(e)
        };
        let aside = place(&mut scene, "Aside", Vec3::new(1000.0, 0.5, 0.0));
        let overhead = place(&mut scene, "Overhead", Vec3::new(0.0, 300.0, 0.0));
        let given = |scene: &Scene| -> Vec<u32> {
            let cams = frame(scene, &mut FrameState::default());
            let Some(cam) = cams.first() else {
                unreachable!()
            };
            cam.items.iter().map(|i| i.id).collect()
        };
        let ids = given(&scene);
        assert!(
            frame(&scene, &mut FrameState::default())[0].view.lights[0]
                .direction
                .abs_diff_eq(Vec3::NEG_Y, 1e-3),
            "the sun shines down"
        );
        assert!(ids.contains(&entity_id(cube)), "in view");
        assert!(ids.contains(&overhead), "out of view, its shadow on it");
        assert!(!ids.contains(&aside), "nowhere near: left out");
        // Left out of what's drawn, it's still kept ready on the GPU (not dropped as unused,
        // and uploaded again, when it's long out of view).
        let cams = frame(&scene, &mut FrameState::default());
        let resident: Vec<u32> = cams[0].resident.iter().map(|i| i.id).collect();
        assert!(resident.contains(&aside), "kept ready");
        assert!(!resident.contains(&entity_id(cube)), "drawn, not twice");
        if let Some(mut l) = scene.get::<Light>(sun) {
            l.shadows = ShadowType::None;
            scene.insert(sun, l);
        }
        let ids = given(&scene);
        assert!(ids.contains(&entity_id(cube)));
        assert!(!ids.contains(&overhead), "no shadows: only what's in view");
    }

    /// The frame a realtime probe is due a capture (which is drawn from what a camera is
    /// given), cameras are given everything; after it, what they can show.
    #[test]
    fn a_realtime_probes_capture_is_given_everything() {
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let Some(mr) = scene.get::<MeshRenderer>(cube) else {
            unreachable!()
        };
        let far = scene.spawn("Far", None);
        scene.set_transform(far, Transform::from_position(Vec3::new(1000.0, 0.5, 0.0)));
        scene.insert(far, mr);
        let probe = scene.spawn("Probe", None);
        scene.insert(
            probe,
            ReflectionProbe {
                mode: ProbeMode::Realtime,
                refresh: ProbeRefresh::OnStart,
                ..Default::default()
            },
        );
        let mut state = FrameState::default();
        let far = entity_id(far);
        let has_far =
            |state: &mut FrameState| frame(&scene, state)[0].items.iter().any(|i| i.id == far);
        assert!(has_far(&mut state), "captured from everything");
        assert!(!has_far(&mut state), "then only what's in reach");
        assert!(!has_far(&mut state));
    }

    #[test]
    fn cameras_see_their_layers_in_their_viewports() {
        let mut scene = Scene::default_3d("t");
        let Some(cam) = scene.main_camera() else {
            unreachable!()
        };
        let cube = first_mesh(&scene);
        scene.set_layer(cube, 3);
        let second = scene.spawn("Second", None);
        scene.insert(
            second,
            Camera {
                depth: 1.0,
                culling_mask: 1 << 3,
                viewport_x: 0.5,
                viewport_width: 0.5,
                viewport_height: 0.25,
                ..Default::default()
            },
        );
        scene.set_transform(second, scene.transform(cam));
        if let Some(mut c) = scene.get::<Camera>(cam) {
            c.culling_mask = !(1 << 3);
            scene.insert(cam, c);
        }
        let cams = frame(&scene, &mut FrameState::default());
        assert_eq!(cams.len(), 2);
        let id = entity_id(cube);
        assert!(
            cams[0].items.iter().all(|i| i.id != id),
            "the first doesn't see layer 3"
        );
        assert_eq!(cams[1].items.len(), 1, "the second sees only it");
        assert_eq!(cams[1].items[0].id, id);
        assert_eq!(
            cams[1].items[0].layer, 3,
            "drawn with its layer (for probes)"
        );
        assert_eq!(
            cams[1].rect,
            [0.5, 0.75, 0.5, 0.25],
            "bottom right, a quarter tall"
        );
    }

    /// What draws is found by its components (renderers, 3D texts) and drawn in hierarchy
    /// order: not what's switched off or under something inactive, and in its new place when
    /// it moves in the hierarchy; the same when drawn again from what was resolved.
    #[test]
    fn renderers_are_drawn_in_hierarchy_order_when_active() {
        use umbara_scene::components::Text3D;
        let mut scene = Scene::default_3d("t");
        let ids =
            |cams: &[CameraDraw]| -> Vec<u32> { cams[0].items.iter().map(|i| i.id).collect() };
        // What the default scene draws, first.
        let before = ids(&frame(&scene, &mut FrameState::default()));
        let renderer = || MeshRenderer::with_mesh("builtin:sphere");
        let group = scene.spawn("Group", None);
        let first = scene.spawn("First", Some(group));
        scene.insert(first, renderer());
        let off = scene.spawn("Off", Some(group));
        scene.insert(
            off,
            MeshRenderer {
                enabled: false,
                ..renderer()
            },
        );
        let hidden = scene.spawn("Hidden", Some(group));
        scene.insert(hidden, renderer());
        scene.set_active(hidden, false);
        let text = scene.spawn("Text", Some(group));
        scene.insert(
            text,
            Text3D {
                text: "Hi".into(),
                ..Default::default()
            },
        );
        let last = scene.spawn("Last", None);
        scene.insert(last, renderer());
        let mut state = FrameState::default();
        let after = |more: [Entity; 3]| -> Vec<u32> {
            before.iter().copied().chain(more.map(entity_id)).collect()
        };
        let want = after([first, text, last]);
        assert_eq!(ids(&frame(&scene, &mut state)), want);
        assert_eq!(
            ids(&frame(&scene, &mut state)),
            want,
            "drawn again: the same"
        );
        // First moves under Last: after it now.
        scene.set_parent(first, Some(last), None);
        assert_eq!(ids(&frame(&scene, &mut state)), after([text, last, first]));
    }

    #[test]
    fn moved_things_remember_where_they_were() {
        let mut scene = Scene::default_3d("t");
        let cube = first_mesh(&scene);
        let mut state = FrameState::default();
        let first = frame(&scene, &mut state);
        assert_eq!(first[0].items[0].prev_model, first[0].items[0].model);
        scene.set_transform(cube, Transform::from_position(Vec3::new(1.0, 0.0, 0.0)));
        let second = frame(&scene, &mut state);
        assert_eq!(second[0].items[0].prev_model, first[0].items[0].model);
        assert_ne!(second[0].items[0].prev_model, second[0].items[0].model);
    }

    /// The default scene drawn on the GPU (skipped without one): sky above, ground below,
    /// the cube in the middle, lit.
    #[test]
    fn the_default_scene_renders() {
        let instance = umbara_render::wgpu::Instance::new(
            umbara_render::wgpu::InstanceDescriptor::new_without_display_handle(),
        );
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
        else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut target = Target::new(&device, [640, 360]);
        let scene = Scene::default_3d("t");
        let mut state = FrameState::default();
        let mut cache = AssetCache::default();
        let started = web_time::Instant::now();
        for _ in 0..3 {
            let input = FrameInput {
                size: target.size,
                dt: 1.0 / 60.0,
            };
            let mut cams = cameras(
                &scene,
                &NoAssets,
                &mut cache,
                &mut state,
                &GraphicsSettings::default(),
                input,
                &|_| false,
            );
            cams[0].view.grid = Some(0.35);
            draw(&mut renderer, &mut target, &mut state, &cams);
        }
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("readback works");
        };
        eprintln!("3 frames in {:?}", started.elapsed());
        let px = |x: u32, y: u32| {
            let i = ((y * 640 + x) * 4) as usize;
            [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
        };
        let sky = px(320, 5);
        assert!(sky[2] > sky[0] && sky[2] > 60, "a blue sky: {sky:?}");
        let ground = px(320, 350);
        assert!(ground.iter().all(|&c| c > 20), "a lit ground: {ground:?}");
    }

    /// Profiles only: a source with one post-processing profile, "warm".
    struct Profiles;

    impl AssetSource for Profiles {
        fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, g: &str) -> Result<ImageData, String> {
            Err(g.to_owned())
        }
        fn load_material(&self, g: &str) -> Result<MaterialData, String> {
            Err(g.to_owned())
        }
        fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
            Default::default()
        }
        fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
            Err(g.to_owned())
        }
        fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
            Err(g.to_owned())
        }
        fn load_text(&self, g: &str) -> Result<String, String> {
            match g {
                "warm" => {
                    let mut p = PostProfile::default();
                    p.bloom.enabled = true;
                    p.ambient_occlusion.enabled = true;
                    p.bloom.intensity = 2.0;
                    p.color_adjustments.enabled = true;
                    p.color_adjustments.temperature = 0.5;
                    Ok(p.to_ron())
                }
                // Only bloom (stronger), the rest off.
                "glow" => {
                    let mut p = no_effects();
                    p.bloom.enabled = true;
                    p.bloom.intensity = 4.0;
                    Ok(p.to_ron())
                }
                _ => Err(g.to_owned()),
            }
        }
    }

    /// Colour grading reaches the renderer when on: its mixer and lift, gamma and gain, and
    /// its curves only when one is bent; the reflections' and depth of field's quality as
    /// steps and samples.
    #[test]
    fn grading_reflections_and_focus_reach_the_renderer() {
        use umbara_scene::components::{ColorGradingEffect, DepthOfFieldEffect};
        let mut p = PostProfile::default();
        assert!(post(&p).grading.is_none(), "off");
        p.color_grading = ColorGradingEffect {
            enabled: true,
            gain: Vec3::splat(0.5),
            ..Default::default()
        };
        let g = post(&p).grading;
        assert!(
            g.as_ref()
                .is_some_and(|g| g.gain == Vec3::splat(0.5) && g.curves.is_none())
        );
        p.color_grading.master_curve = umbara_scene::curves::Curve::linear(0.2, 1.0);
        let g = post(&p).grading;
        let curves = g.and_then(|g| g.curves);
        assert!(
            curves
                .as_ref()
                .is_some_and(|c| (c[0][0] - 0.2).abs() < 1e-6)
        );
        // The same next frame (not uploaded again); bent otherwise, others.
        let again = post(&p).grading.and_then(|g| g.curves);
        assert!(
            curves
                .as_ref()
                .zip(again.as_ref())
                .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
        );
        p.color_grading.master_curve = umbara_scene::curves::Curve::linear(0.3, 1.0);
        let other = post(&p).grading.and_then(|g| g.curves);
        assert!(other.is_some_and(|c| (c[0][0] - 0.3).abs() < 1e-6));
        p.reflections.enabled = true;
        p.reflections.quality = QualityLevel::High;
        p.depth_of_field = DepthOfFieldEffect {
            enabled: true,
            mode: DepthOfFieldMode::Physical,
            quality: QualityLevel::Low,
            max_blur: 20.0,
            ..Default::default()
        };
        let out = post(&p);
        assert_eq!((out.ssr_steps, out.dof_samples), (64, 16));
        assert!(!out.ssr_ray_traced, "screen-space unless asked");
        p.reflections.tracing = settings::ReflectionTracing::RayTraced;
        assert!(post(&p).ssr_ray_traced);
        assert!(out.dof_physical && out.dof_radius == 20.0);
    }

    /// A profile's lookup tables are loaded: tonemapping's in Lookup mode only, colour
    /// grading's when it's on; an image that isn't a LUT, or none showing, is left out.
    #[test]
    fn lookup_tables_load_with_their_effects() {
        use umbara_scene::components::{TextureRef, Tonemapper as Mode};
        struct Luts;
        impl AssetSource for Luts {
            fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
                Err(g.to_owned())
            }
            fn load_image(&self, g: &str) -> Result<ImageData, String> {
                match g {
                    "lut" => Ok(umbara_assets::lut::neutral(4)),
                    "photo" => Ok(ImageData {
                        width: 8,
                        height: 8,
                        rgba: vec![128; 256],
                        ..Default::default()
                    }),
                    _ => Err(g.to_owned()),
                }
            }
            fn load_material(&self, g: &str) -> Result<MaterialData, String> {
                Err(g.to_owned())
            }
            fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
                Default::default()
            }
            fn load_render_texture(
                &self,
                g: &str,
            ) -> Result<umbara_assets::RenderTextureData, String> {
                Err(g.to_owned())
            }
            fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
                Err(g.to_owned())
            }
            fn load_text(&self, g: &str) -> Result<String, String> {
                Err(g.to_owned())
            }
        }
        let mut cache = AssetCache::default();
        let mut p = PostProfile::default();
        p.tonemapping.enabled = true;
        p.tonemapping.lookup = TextureRef::new("lut");
        p.tonemapping.contribution = 0.5;
        p.color_grading.lookup = TextureRef::new("lut");
        let looked = |p: &PostProfile, cache: &mut AssetCache| {
            let mut out = post(p);
            lookups(&mut out, p, &Luts, cache);
            out
        };
        let out = looked(&p, &mut cache);
        assert!(out.tonemap_lookup.is_none(), "not in Lookup mode");
        assert!(out.grading_lookup.is_none(), "grading off");
        p.tonemapping.mode = Mode::Lookup;
        p.color_grading.enabled = true;
        let out = looked(&p, &mut cache);
        assert_eq!(out.tonemapper, Tonemapper::Lookup);
        let Some(t) = out.tonemap_lookup else {
            unreachable!("tonemapping's")
        };
        assert_eq!((t.texture.image.width, t.contribution), (16, 0.5));
        assert!(out.grading_lookup.is_some_and(|g| g.contribution == 1.0));
        p.color_grading.lookup = TextureRef::new("photo");
        p.tonemapping.contribution = 0.0;
        let out = looked(&p, &mut cache);
        assert!(out.grading_lookup.is_none(), "8 x 8 isn't a LUT");
        assert!(out.tonemap_lookup.is_none(), "none of it shows");
    }

    /// Ambient occlusion and GI at the resolution the profile picks: AO full unless asked,
    /// GI traced at half unless asked, every pixel at Full.
    #[test]
    fn ao_and_gi_take_their_resolution() {
        use umbara_scene::components::{AoResolution, GiResolution};
        let mut p = PostProfile::default();
        p.ambient_occlusion.enabled = true;
        p.global_illumination.enabled = true;
        let out = post(&p);
        assert!(!out.ao_half);
        assert_eq!(out.ssgi.map(|g| g.divisor), Some(2));
        p.ambient_occlusion.resolution = AoResolution::Half;
        p.global_illumination.resolution = GiResolution::Full;
        let out = post(&p);
        assert!(out.ao_half);
        assert_eq!(out.ssgi.map(|g| g.divisor), Some(1));
        let Ok(read) = PostProfile::from_ron(&p.to_ron()) else {
            unreachable!("reads")
        };
        assert_eq!(read.ambient_occlusion.resolution, AoResolution::Half);
        assert_eq!(read.global_illumination.resolution, GiResolution::Full);
    }

    /// A profile without an effect's section doesn't have that effect (tonemapping, bloom
    /// and ambient occlusion included): the image as it is. A new project's starts with
    /// tonemapping only.
    #[test]
    fn effects_a_profile_lacks_are_off() {
        let Ok(p) = PostProfile::from_ron("(exposure: (enabled: true))") else {
            unreachable!("reads")
        };
        let out = post(&p);
        assert_eq!(out.tonemapper, umbara_render::Tonemapper::None);
        assert_eq!(out.bloom_intensity, 0.0);
        let mut q = Quality::default();
        profile_quality(&mut q, &p);
        assert!(!q.bloom);
        assert_eq!(q.ambient_occlusion, AmbientOcclusion::Off);
        // A new profile has no effects: no tonemapping, bloom or ambient occlusion.
        let new = PostProfile::default();
        assert!(
            ["tonemapping", "bloom", "ambient_occlusion"]
                .iter()
                .all(|e| !new.has_effect(e))
        );
    }

    #[test]
    fn cameras_finish_their_image_with_their_profile() {
        let mut scene = Scene::default_3d("t");
        let Some(cam) = scene.main_camera() else {
            unreachable!()
        };
        let graphics = GraphicsSettings {
            post_profile: umbara_scene::components::PostProfileRef::new("warm"),
            ..Default::default()
        };
        let mut cache = AssetCache::default();
        let mut state = FrameState::default();
        let input = FrameInput {
            size: [160, 90],
            dt: 1.0 / 60.0,
        };
        let mut look = |scene: &Scene| {
            let v = &cameras(
                scene,
                &Profiles,
                &mut cache,
                &mut state,
                &graphics,
                input,
                &|_| false,
            )[0]
            .view;
            (v.post.clone(), v.quality)
        };
        // The default scene's global volume names no profile: the default one.
        let (p, q) = look(&scene);
        assert_eq!((p.bloom_intensity, p.temperature), (2.0, 0.5));
        assert_eq!(q.anti_aliasing, AntiAliasing::Smaa);
        assert_eq!(q.ambient_occlusion, AmbientOcclusion::Cortao);
        let Some(volume) = scene.find("Post Process Volume") else {
            unreachable!()
        };
        // A volume naming a missing profile changes nothing.
        let set = |scene: &mut Scene, profile: &str, weight: f32| {
            scene.insert(
                volume,
                umbara_scene::components::Volume {
                    profile: umbara_scene::components::PostProfileRef::new(profile),
                    weight,
                    ..Default::default()
                },
            );
        };
        set(&mut scene, "missing", 1.0);
        assert_eq!(look(&scene).0.bloom_intensity, 2.0);
        // Half of one with only stronger bloom: the bloom halfway, the rest as it was.
        set(&mut scene, "glow", 0.5);
        let (p, q) = look(&scene);
        assert!(
            (p.bloom_intensity - 3.0).abs() < 1e-4,
            "{}",
            p.bloom_intensity
        );
        assert_eq!(p.temperature, 0.5);
        assert_eq!(
            q.anti_aliasing,
            AntiAliasing::Smaa,
            "the camera's, not the volume's"
        );
        // A camera's own anti-aliasing, and without post-processing none of the rest (but
        // still its anti-aliasing).
        let mut c = scene.get::<Camera>(cam).unwrap_or_default();
        c.anti_aliasing = settings::AntiAliasing::Taa;
        c.taa_history = 0.8;
        c.taa_clip = 9.0;
        scene.insert(cam, c);
        let q = look(&scene).1;
        assert_eq!(
            (q.anti_aliasing, q.taa_history, q.taa_clip),
            (AntiAliasing::Taa, 0.8, 2.0),
            "its TAA's settings, within their range"
        );
        c.anti_aliasing = settings::AntiAliasing::Fxaa;
        c.msaa = settings::Msaa::X4;
        scene.insert(cam, c);
        let q = look(&scene).1;
        assert_eq!((q.anti_aliasing, q.msaa), (AntiAliasing::Fxaa, 4));
        c.post_processing = false;
        scene.insert(cam, c);
        let (p, q) = look(&scene);
        assert_eq!(p.bloom_intensity, 0.0);
        assert_eq!(q.anti_aliasing, AntiAliasing::Fxaa);
        assert_eq!(q.ambient_occlusion, AmbientOcclusion::Off);
        // Nor one whose volume mask leaves the volume's layer out.
        c.post_processing = true;
        c.volume_mask = !(1 << 5);
        scene.insert(cam, c);
        scene.set_layer(volume, 5);
        assert_eq!(look(&scene).0.bloom_intensity, 2.0, "only the default");
    }

    #[test]
    fn lod_groups_show_one_level() {
        let mut scene = Scene::default_3d("t");
        let group = scene.spawn("LOD", None);
        scene.insert(group, LodGroup::default());
        for i in 0..2 {
            let c = scene.spawn(&format!("LOD{i}"), Some(group));
            scene.insert(c, MeshRenderer::default());
        }
        // The default scene's ground and cube, and one level of the group.
        assert_eq!(frame(&scene, &mut FrameState::default())[0].items.len(), 3);
        scene.set_transform(group, Transform::from_position(Vec3::new(0.0, 0.0, -400.0)));
        assert_eq!(
            frame(&scene, &mut FrameState::default())[0].items.len(),
            2,
            "culled far away"
        );
    }
}
