//! The Scene and Game views.
//!
//! The world is drawn by `umbara_render` (wgpu: Vulkan, Metal or DX12) into offscreen targets
//! that egui shows as images. Over them, egui's painter draws what only the editor shows:
//! the selection's outline, the transform gizmos, the icons of cameras and lights, the
//! selection rectangle and the orientation gizmo.
//!
//! The gizmo works on the whole selection (its top entities), around the active
//! entity (Pivot) or their middle (Center), along the world's axes (Global) or the active
//! entity's (Local). Ctrl snaps to increments while dragging, and V snaps to vertices.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui_wgpu;
use egui::{Color32, Key, PointerButton, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use glam::camera::rh::proj::directx;
use glam::{EulerRot, Mat4, Quat, Vec3, Vec4, Vec4Swizzles};
use serde::{Deserialize, Serialize};
use umbara_assets::{AssetCache, AssetDb, MeshData};
use umbara_render::{Renderer, Target};
use umbara_runtime::frame::{self, CameraDraw, FrameInput, FrameState};
use umbara_scene::components::{Camera, Light, LightKind, MeshRenderer, Projection, Transform};
use umbara_scene::settings::GraphicsSettings;
use umbara_scene::{Entity, Scene};

use crate::hierarchy::Visibility;
use crate::icons;
use crate::project_browser::AssetDrag;
use crate::selection::Selection;
use crate::theme::Tokens;

/// What a drag in the Scene view does, with the tools (Q, W, E, R, Y).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    Hand,
    #[default]
    Move,
    Rotate,
    Scale,
    /// Move, rotate and scale (uniformly) at once.
    Transform,
}

impl Tool {
    pub const ALL: [Tool; 5] = [
        Tool::Hand,
        Tool::Move,
        Tool::Rotate,
        Tool::Scale,
        Tool::Transform,
    ];

    pub fn icon(self) -> &'static str {
        match self {
            Tool::Hand => "hand",
            Tool::Move => "move",
            Tool::Rotate => "rotate-cw",
            Tool::Scale => "scale",
            Tool::Transform => "transform",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Tool::Hand => "View tool: drag to pan",
            Tool::Move => "Move tool",
            Tool::Rotate => "Rotate tool",
            Tool::Scale => "Scale tool",
            Tool::Transform => "Transform tool: move, rotate and scale",
        }
    }

    /// The shortcut that picks it.
    pub fn command(self) -> crate::shortcuts::Command {
        use crate::shortcuts::Command;
        match self {
            Tool::Hand => Command::ToolView,
            Tool::Move => Command::ToolMove,
            Tool::Rotate => Command::ToolRotate,
            Tool::Scale => Command::ToolScale,
            Tool::Transform => Command::ToolTransform,
        }
    }
}

/// Where the gizmo sits (Z toggles).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PivotMode {
    /// On the active entity.
    #[default]
    Pivot,
    /// In the middle of the selection.
    Center,
}

/// Which axes the gizmo uses (X toggles).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Space {
    #[default]
    Global,
    /// The active entity's.
    Local,
}

/// The Scene view's settings, kept across restarts.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewOptions {
    pub pivot: PivotMode,
    pub space: Space,
    /// What Ctrl snaps to while dragging: units, degrees, and scale steps.
    pub snap_move: f32,
    pub snap_rotate: f32,
    pub snap_scale: f32,
    /// Flying speed, changed with the wheel while flying.
    pub camera_speed: f32,
    /// What the Scene view draws over the world (the toolbar's Gizmos menu).
    pub gizmos: Gizmos,
}

/// The Scene view's gizmos: what it draws over the world besides the selection's handles.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gizmos {
    /// All of them, at once.
    pub show: bool,
    /// Cameras' and lights' icons.
    pub icons: bool,
    pub camera_frustums: bool,
    /// The selected lights' reach: point lights' sphere, spot lights' cone.
    pub light_ranges: bool,
    pub reflection_probes: bool,
    /// Local post-processing volumes' shapes.
    pub volumes: bool,
    /// Every collider (physics debug); the selection's are drawn anyway.
    pub all_colliders: bool,
    /// The move, rotate and scale handles' size on screen (1: 90 points long).
    pub handle_size: f32,
}

impl Default for Gizmos {
    fn default() -> Self {
        Gizmos {
            show: true,
            icons: true,
            camera_frustums: true,
            light_ranges: true,
            reflection_probes: true,
            volumes: true,
            all_colliders: false,
            handle_size: 1.35,
        }
    }
}

impl Default for ViewOptions {
    fn default() -> Self {
        ViewOptions {
            pivot: PivotMode::Pivot,
            space: Space::Global,
            snap_move: 0.25,
            snap_rotate: 15.0,
            snap_scale: 0.1,
            camera_speed: 1.0,
            gizmos: Gizmos::default(),
        }
    }
}

const AXIS_COLORS: [Color32; 3] = [
    Color32::from_rgb(232, 72, 72),
    Color32::from_rgb(110, 200, 70),
    Color32::from_rgb(70, 130, 240),
];
const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];
const SELECTION: Color32 = Color32::from_rgb(247, 162, 27);
const HOVERED_AXIS: Color32 = Color32::from_rgb(250, 220, 80);
const CENTER_HANDLE: Color32 = Color32::from_rgb(220, 220, 220);

/// The project's assets, as the views need them: to find meshes and textures.
pub struct Assets<'a> {
    pub db: &'a AssetDb,
    pub cache: &'a mut AssetCache,
    /// The project's graphics quality.
    pub graphics: &'a GraphicsSettings,
}

impl Assets<'_> {
    pub fn mesh(&mut self, scene: &Scene, e: Entity) -> Option<Arc<MeshData>> {
        if let Some(name) = umbara_scene::spline::renderer_mesh(scene, e) {
            return self.cache.mesh(self.db, &name);
        }
        let mr = scene.get::<MeshRenderer>(e)?;
        self.cache.mesh(self.db, &mr.mesh.0)
    }
}

/// The GPU side of the views: the renderer and one target per view, shown through egui.
pub struct Gpu {
    renderer: Renderer,
    state: egui_wgpu::RenderState,
    targets: [Option<Target>; 4],
    textures: [Option<egui::TextureId>; 4],
    /// What each view's frames keep (motion, materials, render textures).
    frames: [FrameState; 4],
    /// What the Scene view drew last, for picking by ID: its view and meshes, at its size.
    scene_drawn: Option<(CameraDraw, [u32; 2])>,
    /// Small renders kept until what they show changes (material thumbnails), by key.
    thumbs: std::collections::HashMap<String, Thumb>,
    /// The Game view's frames made between two drawn (frame generation), shown through egui,
    /// and the images they show (as the target numbers them).
    generated: Vec<egui::TextureId>,
    generated_serial: u64,
}

/// A small render and what it showed (`version`), to draw again only when that changes.
struct Thumb {
    target: Target,
    texture: egui::TextureId,
    version: u64,
}

/// The longest a capture for an agent waits for the GPU (see [`Gpu::finish`]).
pub const CAPTURE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

const SCENE_SLOT: usize = 0;
const GAME_SLOT: usize = 1;

impl Gpu {
    /// The Scene and Game views' latest GPU times, for the Profiler.
    pub fn timings(&self) -> (crate::profiler::GpuView, crate::profiler::GpuView) {
        let view = |slot: usize| {
            self.targets[slot]
                .as_ref()
                .map(|t| crate::profiler::GpuView {
                    ms: t.gpu_ms(),
                    passes: t.gpu_passes().to_vec(),
                })
                .unwrap_or_default()
        };
        (view(SCENE_SLOT), view(GAME_SLOT))
    }
}
/// The Inspector's preview of an asset.
const PREVIEW_SLOT: usize = 2;
/// The Shader Graph editor's preview of the shader it makes.
const GRAPH_PREVIEW_SLOT: usize = 3;

impl Gpu {
    /// The GPU, for work besides drawing the views (capturing impostors).
    pub fn device_queue(&self) -> (&umbara_render::wgpu::Device, &umbara_render::wgpu::Queue) {
        (&self.state.device, &self.state.queue)
    }

    /// The views read the scene's lightmap again (it was baked again).
    pub fn forget_lightmap(&mut self) {
        for f in &mut self.frames {
            f.forget_lightmap();
        }
    }

    /// The views read the scene's occlusion culling again (it was baked again).
    pub fn forget_occlusion(&mut self) {
        for f in &mut self.frames {
            f.forget_occlusion();
        }
    }

    /// The Scene view culled as a camera where it is would be (Window > Occlusion Culling's
    /// Visualize).
    pub fn set_occlusion_preview(&mut self, on: bool) {
        self.frames[SCENE_SLOT].set_occlusion_preview(on);
    }

    /// The camera the preview culls as (one selected): where it is and its view-projection.
    /// None: as a camera where the Scene view is.
    pub fn set_occlusion_camera(&mut self, camera: Option<(glam::Vec3, glam::Mat4)>) {
        self.frames[SCENE_SLOT].set_occlusion_camera(camera);
    }

    /// How many objects the Scene view's last frame left out by occlusion culling (while it
    /// shows it).
    pub fn scene_occlusion_culled(&self) -> usize {
        self.frames[SCENE_SLOT].occlusion_culled()
    }

    pub fn new(state: &egui_wgpu::RenderState) -> Self {
        Gpu {
            renderer: Renderer::new(&state.device, &state.queue),
            state: state.clone(),
            targets: [None, None, None, None],
            textures: [None, None, None, None],
            frames: [
                FrameState::default(),
                FrameState::default(),
                FrameState::default(),
                FrameState::default(),
            ],
            scene_drawn: None,
            thumbs: std::collections::HashMap::new(),
            generated: Vec::new(),
            generated_serial: 0,
        }
    }

    /// The egui texture showing the Game view's `i`th frame made between the last two drawn
    /// (frame generation), when there's one.
    fn generated_texture(&mut self, i: usize) -> Option<egui::TextureId> {
        let target = self.targets[GAME_SLOT].as_ref()?;
        let (view, serial) = target.generated_view(i)?;
        if serial != self.generated_serial {
            // Made again: what each texture shows is shown again.
            self.generated_serial = serial;
            let mut r = self.state.renderer.write();
            for id in self.generated.drain(..) {
                r.free_texture(&id);
            }
        }
        if let Some(&id) = self.generated.get(i) {
            return Some(id);
        }
        let mut r = self.state.renderer.write();
        while self.generated.len() <= i {
            let k = self.generated.len();
            let (view, _) = target.generated_view(k).unwrap_or((view, serial));
            let id = r.register_native_texture(
                &self.state.device,
                view,
                umbara_render::wgpu::FilterMode::Linear,
            );
            self.generated.push(id);
        }
        self.generated.get(i).copied()
    }

    /// Draws `cams` into the view's target (sized `px`) and returns the egui texture showing
    /// it.
    fn draw(&mut self, slot: usize, px: [u32; 2], cams: &[CameraDraw]) -> Option<egui::TextureId> {
        let target = self.targets.get_mut(slot)?;
        let recreated = self.renderer.fit(target, px);
        let target = target.as_mut()?;
        let tex_slot = self.textures.get_mut(slot)?;
        if recreated || tex_slot.is_none() {
            let mut r = self.state.renderer.write();
            match *tex_slot {
                Some(id) => r.update_egui_texture_from_wgpu_texture(
                    &self.state.device,
                    target.view(),
                    umbara_render::wgpu::FilterMode::Linear,
                    id,
                ),
                None => {
                    *tex_slot = Some(r.register_native_texture(
                        &self.state.device,
                        target.view(),
                        umbara_render::wgpu::FilterMode::Linear,
                    ));
                }
            }
        }
        frame::draw(&mut self.renderer, target, &mut self.frames[slot], cams);
        *tex_slot
    }
}

impl Gpu {
    /// The entity drawn at `at` (pixels from the Scene view's top left) in what the Scene
    /// view drew last, read from the GPU's ID buffer; `None` inside if nothing is there, or
    /// `None` if the view hasn't drawn yet.
    fn pick_scene(
        &mut self,
        scene: &Scene,
        vis: &Visibility,
        at: [u32; 2],
    ) -> Option<Option<Entity>> {
        let (cam, size) = self.scene_drawn.as_ref()?;
        Some(pick_by_id(
            &mut self.renderer,
            &cam.view,
            &cam.items,
            *size,
            at,
            scene,
            vis,
        ))
    }

    /// Waits up to `timeout` for what was sent to the GPU to be drawn; whether it was. Before
    /// reading back what's drawn next: the read waits only a few seconds, and a slow GPU (a
    /// software one) can be further behind than that.
    pub fn finish(&self, timeout: std::time::Duration) -> bool {
        self.state
            .device
            .poll(umbara_render::wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(timeout),
            })
            .is_ok()
    }

    /// The scene as the Game view shows it, at `size` pixels (see
    /// [`umbara_runtime::capture::capture`]).
    pub fn capture(
        &mut self,
        scene: &Scene,
        assets: &mut Assets,
        size: [u32; 2],
    ) -> Option<umbara_assets::ImageData> {
        umbara_runtime::capture::capture(
            &mut self.renderer,
            &self.state.device,
            &self.state.queue,
            scene,
            assets.db,
            assets.cache,
            assets.graphics,
            size,
        )
    }

    /// Draws a preview scene (see [`crate::preview`]) at `px` pixels, with the ground grid at
    /// 0 if `grid`; the texture showing it. Without temporal effects, which would trail as it
    /// turns.
    pub fn preview(
        &mut self,
        scene: &Scene,
        assets: &mut Assets,
        px: [u32; 2],
        grid: bool,
    ) -> Option<egui::TextureId> {
        self.preview_in(PREVIEW_SLOT, scene, assets, px, grid)
    }

    /// [`Self::preview`], for the Shader Graph editor's preview (a texture of its own).
    pub fn graph_preview(
        &mut self,
        scene: &Scene,
        assets: &mut Assets,
        px: [u32; 2],
    ) -> Option<egui::TextureId> {
        self.preview_in(GRAPH_PREVIEW_SLOT, scene, assets, px, false)
    }

    fn preview_in(
        &mut self,
        slot: usize,
        scene: &Scene,
        assets: &mut Assets,
        px: [u32; 2],
        grid: bool,
    ) -> Option<egui::TextureId> {
        let mut cams = frame::cameras(
            scene,
            assets.db,
            assets.cache,
            &mut self.frames[slot],
            assets.graphics,
            FrameInput {
                size: px,
                dt: 1.0 / 60.0,
            },
            &|_| false,
        );
        if cams.is_empty() {
            return None;
        }
        // The texture quality the views draw at (the game's in Play, which scripts may have
        // changed): at another, every texture would be uploaded again twice a frame.
        let textures = self.renderer.texture_quality();
        for c in &mut cams {
            let q = &mut c.view.quality;
            q.render_scale = 1.0;
            q.upscaler = umbara_render::Upscaler::Bilinear;
            q.texture_reduction = textures;
            if q.anti_aliasing == umbara_render::AntiAliasing::Taa {
                q.anti_aliasing = umbara_render::AntiAliasing::Smaa;
            }
            if grid {
                c.view.grid = Some(0.3);
            }
            // The asset as it is: not through the project's own effects.
            c.view.effects.clear();
        }
        self.draw(slot, px, &cams)
    }

    /// The thumbnail kept as `key`, if it shows `version` at `px` (nothing is drawn).
    pub fn thumbnail_ready(
        &self,
        key: &str,
        version: u64,
        px: [u32; 2],
    ) -> Option<egui::TextureId> {
        self.thumbs
            .get(key)
            .filter(|t| t.version == version && t.target.size == px)
            .map(|t| t.texture)
    }

    /// Lets go of every thumbnail (another project, or this one closed).
    pub fn forget_thumbnails(&mut self) {
        for (_, t) in self.thumbs.drain() {
            self.state.renderer.write().free_texture(&t.texture);
        }
    }

    /// A small render of `scene` at `px` pixels, kept as `key` and drawn again only when
    /// `version` (what it shows) or its size changes. A few frames settle exposure.
    /// `cut_out`: with no background (a model's), its edges see-through as they cover it.
    pub fn thumbnail(
        &mut self,
        key: &str,
        version: u64,
        scene: &Scene,
        assets: &mut Assets,
        px: [u32; 2],
        cut_out: bool,
    ) -> Option<egui::TextureId> {
        if let Some(t) = self.thumbs.get(key)
            && t.version == version
            && t.target.size == px
        {
            return Some(t.texture);
        }
        let mut state = FrameState::default();
        // Drawn again into the same target (same size): it stays registered with egui as it
        // was. Another size: a new target, the old one's registration freed.
        let (mut target, registered) = match self.thumbs.remove(key) {
            Some(t) if t.target.size == px => (t.target, Some(t.texture)),
            Some(t) => {
                self.state.renderer.write().free_texture(&t.texture);
                (Target::new(&self.state.device, px), None)
            }
            None => (Target::new(&self.state.device, px), None),
        };
        let forget = |gpu: &mut Self| {
            if let Some(id) = registered {
                gpu.state.renderer.write().free_texture(&id);
            }
        };
        // Cut out: drawn on black and on white; how much a pixel changes between them is how
        // much background shows through it (all of it around the model, none on it, some on
        // its edges).
        let clears: &[Option<Vec3>] = if cut_out {
            &[Some(Vec3::ONE), Some(Vec3::ZERO)]
        } else {
            &[None]
        };
        let mut on_white = None;
        for clear in clears {
            for _ in 0..6 {
                let mut cams = frame::cameras(
                    scene,
                    assets.db,
                    assets.cache,
                    &mut state,
                    assets.graphics,
                    FrameInput {
                        size: px,
                        dt: 1.0 / 60.0,
                    },
                    &|_| false,
                );
                if cams.is_empty() {
                    forget(self);
                    return None;
                }
                // At the views' texture quality, as previews are.
                let textures = self.renderer.texture_quality();
                for c in &mut cams {
                    let q = &mut c.view.quality;
                    q.render_scale = 1.0;
                    q.upscaler = umbara_render::Upscaler::Bilinear;
                    q.texture_reduction = textures;
                    if q.anti_aliasing == umbara_render::AntiAliasing::Taa {
                        q.anti_aliasing = umbara_render::AntiAliasing::Smaa;
                    }
                    c.view.effects.clear();
                    if let Some(color) = clear {
                        c.view.clear = umbara_render::Clear::Color(*color);
                        c.view.post.vignette_intensity = 0.0;
                        c.view.quality.bloom = false;
                    }
                }
                frame::draw(&mut self.renderer, &mut target, &mut state, &cams);
            }
            if cut_out && on_white.is_none() {
                on_white = self.renderer.read_pixels(&target);
            }
        }
        if let (Some(white), Some(black)) = (
            on_white,
            cut_out
                .then(|| self.renderer.read_pixels(&target))
                .flatten(),
        ) {
            let rgba = cut_out_pixels(&black.rgba, &white.rgba);
            self.state.queue.write_texture(
                target.texture().as_image_copy(),
                &rgba,
                umbara_render::wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(px[0] * 4),
                    rows_per_image: Some(px[1]),
                },
                umbara_render::wgpu::Extent3d {
                    width: px[0],
                    height: px[1],
                    depth_or_array_layers: 1,
                },
            );
        }
        // Shown, not drawn each frame: its image alone kept (a render target's every image,
        // for each of the project's models and materials, stayed for the session).
        target.keep_image_only();
        let texture = registered.unwrap_or_else(|| {
            self.state.renderer.write().register_native_texture(
                &self.state.device,
                target.view(),
                umbara_render::wgpu::FilterMode::Linear,
            )
        });
        self.thumbs.insert(
            key.to_owned(),
            Thumb {
                target,
                texture,
                version,
            },
        );
        Some(texture)
    }

    /// The largest side a capture can have.
    pub fn max_size(&self) -> u32 {
        self.state.device.limits().max_texture_dimension_2d
    }

    /// Bakes a reflection probe at `center` (see [`Renderer::bake_probe`]): what's on the
    /// layers of `culling_mask`.
    pub fn bake_probe(
        &mut self,
        template: &umbara_render::View,
        items: &[umbara_render::DrawItem],
        center: Vec3,
        culling_mask: u32,
    ) -> Option<umbara_render::probes::ProbeImage> {
        self.renderer
            .bake_probe(template, items, center, culling_mask)
    }

    /// A reflection probe baked from a panorama (see [`Renderer::bake_probe_from_panorama`]).
    pub fn bake_probe_from_panorama(
        &mut self,
        image: &umbara_assets::ImageData,
    ) -> Option<umbara_render::probes::ProbeImage> {
        self.renderer.bake_probe_from_panorama(image)
    }

    /// Lightmaps baked (see [`umbara_render::lightmap`]).
    #[allow(clippy::too_many_arguments)]
    pub fn bake_lightmap(
        &mut self,
        template: &umbara_render::View,
        items: &[umbara_render::DrawItem],
        targets: &[umbara_render::lightmap::LightmapTarget],
        size: [u32; 2],
        samples: u32,
        bounces: u32,
    ) -> Option<Vec<[f32; 4]>> {
        self.renderer.bake_lightmap(
            template,
            items,
            targets,
            size,
            samples,
            bounces,
            &mut |_| {},
        )
    }

    /// A light probe at `center`, baked (see [`umbara_render::light_probes`]).
    pub fn bake_light_probe(
        &mut self,
        template: &umbara_render::View,
        items: &[umbara_render::DrawItem],
        center: Vec3,
    ) -> Option<[f32; umbara_render::light_probes::SH]> {
        self.renderer.bake_light_probe(template, items, center)
    }
}

/// What reflection probes bake (see [`frame::bake_view`]).
pub fn bake_view(
    scene: &Scene,
    assets: &mut Assets,
) -> (umbara_render::View, Vec<umbara_render::DrawItem>) {
    frame::bake_view(scene, assets.db, assets.cache, assets.graphics)
}

/// The nearest the Scene view's far plane comes, in metres (a circuit's mountains).
const SCENE_VIEW_FAR: f32 = 10_000.0;

/// The Scene view's camera: it orbits `pivot` at `distance`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorCamera {
    pub pivot: Vec3,
    /// Radians around +Y.
    pub yaw: f32,
    /// Radians, up is positive.
    pub pitch: f32,
    pub distance: f32,
    /// Vertical, in degrees.
    pub fov: f32,
    /// Isometric (orthographic) rather than perspective.
    pub orthographic: bool,
    /// 2D mode: looking down -Z, orthographic, panning instead of turning.
    pub two_d: bool,
}

impl Default for EditorCamera {
    fn default() -> Self {
        EditorCamera {
            pivot: Vec3::new(0.0, 0.5, 0.0),
            yaw: 35f32.to_radians(),
            pitch: -24f32.to_radians(),
            distance: 11.0,
            fov: 60.0,
            orthographic: false,
            two_d: false,
        }
    }
}

impl EditorCamera {
    pub fn rotation(&self) -> Quat {
        if self.two_d {
            Quat::IDENTITY
        } else {
            Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
        }
    }

    pub fn forward(&self) -> Vec3 {
        self.rotation() * Vec3::NEG_Z
    }

    pub fn position(&self) -> Vec3 {
        self.pivot - self.forward() * self.distance
    }

    fn ortho(&self) -> bool {
        self.orthographic || self.two_d
    }

    /// Half the view's height at the pivot, in world units.
    fn half_height(&self) -> f32 {
        self.distance * (self.fov.to_radians() * 0.5).tan()
    }

    fn proj(&self, rect: Rect) -> Proj {
        let aspect = (rect.width() / rect.height().max(1.0)).max(0.01);
        let near = (self.distance * 0.002).clamp(0.01, 1.0);
        // As far as a scene reaches (its mountains, kilometres off), however close the view
        // is focused: closer, it cut them out and the sky showed through.
        let far = (near * 1e5).max(SCENE_VIEW_FAR);
        let proj = if self.ortho() {
            let h = self.half_height();
            // Things behind the eye still show, as in any isometric view.
            let depth = (self.distance * 100.0).max(2000.0);
            directx::orthographic(-h * aspect, h * aspect, -h, h, -depth, depth)
        } else {
            directx::perspective(self.fov.to_radians(), aspect, near, far)
        };
        let near_far = if self.ortho() {
            let depth = (self.distance * 100.0).max(2000.0);
            [-depth, depth]
        } else {
            [near, far]
        };
        Proj::new(
            self.position(),
            self.rotation(),
            proj,
            rect,
            self.ortho(),
            near_far,
        )
    }

    /// Turns to look along `dir`, keeping the pivot.
    fn look_along(&mut self, dir: Vec3) {
        self.pitch = dir.y.clamp(-1.0, 1.0).asin().clamp(-1.55, 1.55);
        if dir.x.abs() + dir.z.abs() > 1e-4 {
            self.yaw = (-dir.x).atan2(-dir.z);
        }
    }
}

/// A camera's projection onto a rect of the screen.
#[derive(Clone, Copy)]
pub struct Proj {
    view: Mat4,
    proj: Mat4,
    near_far: [f32; 2],
    view_proj: Mat4,
    inv_view_proj: Mat4,
    rect: Rect,
    rotation: Quat,
    orthographic: bool,
}

impl Proj {
    fn new(
        eye: Vec3,
        rotation: Quat,
        proj: Mat4,
        rect: Rect,
        orthographic: bool,
        near_far: [f32; 2],
    ) -> Proj {
        let view = Mat4::from_rotation_translation(rotation, eye).inverse();
        let view_proj = proj * view;
        Proj {
            view,
            proj,
            near_far,
            view_proj,
            inv_view_proj: view_proj.inverse(),
            rect,
            rotation,
            orthographic,
        }
    }

    /// The renderer's view through this projection.
    fn render_view(&self) -> umbara_render::View {
        umbara_render::View::new(
            self.view,
            self.proj,
            self.orthographic,
            self.near_far[0],
            self.near_far[1],
        )
    }

    fn clip(&self, p: Vec3) -> Vec4 {
        self.view_proj * p.extend(1.0)
    }

    fn screen_point(&self, c: Vec4) -> Pos2 {
        let n = c.xyz() / c.w;
        pos2(
            self.rect.left() + (n.x + 1.0) * 0.5 * self.rect.width(),
            self.rect.top() + (1.0 - n.y) * 0.5 * self.rect.height(),
        )
    }

    /// Where `p` lands on screen, if it's in front of the camera.
    pub fn project(&self, p: Vec3) -> Option<Pos2> {
        let c = self.clip(p);
        (c.z >= 0.0 && c.w > 1e-6).then(|| self.screen_point(c))
    }

    /// The part of the segment in front of the camera, on screen.
    fn segment(&self, a: Vec3, b: Vec3) -> Option<(Pos2, Pos2)> {
        let (mut a, mut b) = (self.clip(a), self.clip(b));
        if a.z < 0.0 && b.z < 0.0 {
            return None;
        }
        if a.z < 0.0 {
            a = a.lerp(b, a.z / (a.z - b.z));
        } else if b.z < 0.0 {
            b = b.lerp(a, b.z / (b.z - a.z));
        }
        Some((self.screen_point(a), self.screen_point(b)))
    }

    /// The ray from the eye through a point of the screen.
    pub fn ray(&self, p: Pos2) -> (Vec3, Vec3) {
        let x = (p.x - self.rect.left()) / self.rect.width() * 2.0 - 1.0;
        let y = 1.0 - (p.y - self.rect.top()) / self.rect.height() * 2.0;
        let near = self.inv_view_proj * Vec4::new(x, y, 0.0, 1.0);
        let far = self.inv_view_proj * Vec4::new(x, y, 1.0, 1.0);
        let (near, far) = (near.xyz() / near.w, far.xyz() / far.w);
        (near, (far - near).normalize_or(Vec3::NEG_Z))
    }

    /// World units per screen point at `p`: keeps gizmos the same size on screen.
    fn units_per_point(&self, p: Vec3) -> f32 {
        let a = self.project(p);
        let b = self.project(p + self.rotation * Vec3::X * 0.1);
        match (a, b) {
            (Some(a), Some(b)) if a.distance(b) > 1e-4 => 0.1 / a.distance(b),
            _ => 0.01,
        }
    }
}

/// Where the app leaves the lines the game's scripts drew (`Debug`) for the views to show.
pub fn debug_lines_id() -> egui::Id {
    egui::Id::new("script-debug-lines")
}

/// The lines the game's scripts drew this frame.
fn debug_lines(ctx: &egui::Context) -> std::sync::Arc<Vec<umbara_script::DebugLine>> {
    ctx.data(|d| d.get_temp(debug_lines_id()))
        .unwrap_or_default()
}

fn debug_color(c: Vec3) -> Color32 {
    let c = (c.clamp(Vec3::ZERO, Vec3::ONE) * 255.0).round();
    Color32::from_rgb(c.x as u8, c.y as u8, c.z as u8)
}

/// A mirror ball at each enabled reflection probe (not hidden), for the Scene view: what it
/// reflects is the probe's image. Clicking one picks its probe.
fn probe_balls(scene: &Scene, vis: &Visibility) -> Vec<umbara_render::DrawItem> {
    use std::sync::OnceLock;
    static CHROME: OnceLock<Arc<umbara_render::Material>> = OnceLock::new();
    let chrome = CHROME
        .get_or_init(|| {
            Arc::new(umbara_render::Material {
                key: "probe ball".to_owned(),
                base_color: [1.0, 1.0, 1.0, 1.0],
                metallic: 1.0,
                smoothness: 1.0,
                ..Default::default()
            })
        })
        .clone();
    let Some(mesh) = umbara_assets::mesh::builtin("sphere") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in scene.walk() {
        let Some(p) = scene.get::<umbara_scene::components::ReflectionProbe>(e) else {
            continue;
        };
        if !p.enabled || !scene.active_in_hierarchy(e) || vis.is_hidden(scene, e) {
            continue;
        }
        let at = scene.global_matrix(e).transform_point3(Vec3::ZERO);
        let model =
            Mat4::from_scale_rotation_translation(Vec3::splat(0.5), glam::Quat::IDENTITY, at);
        out.push(umbara_render::DrawItem {
            mesh_key: "builtin:sphere".into(),
            mesh: mesh.clone(),
            material: chrome.clone(),
            model,
            prev_model: model,
            tint: [1.0; 4],
            cast_shadows: false,
            receive_shadows: false,
            receive_decals: false,
            id: frame::entity_id(e),
            skin: None,
            light: None,
            lightmap: None,
            shadow_only: false,
            layer: 0,
            light_layers: u8::MAX,
            probe_anchor: None,
        });
    }
    out
}

/// At most this many vertices are put on screen for the selection's outlines each frame,
/// shared among the selected meshes (however many are selected).
const OUTLINE_POINTS: usize = 200_000;

/// The outlines of the selected meshes shown (`selected` among `shown`, in one pass over
/// them): the hull of each one's vertices as `project` puts them on screen. Each mesh gets
/// its share of [`OUTLINE_POINTS`] (every few of its vertices), or, with so much selected
/// that a share is too few to outline it, the corners of its box.
fn outlines(
    shown: &[Entity],
    selected: &umbara_scene::EntitySet,
    mesh_of: &mut dyn FnMut(Entity) -> Option<(Arc<MeshData>, Mat4)>,
    project: &dyn Fn(Vec3) -> Option<Pos2>,
) -> Vec<Vec<Pos2>> {
    let outlined: Vec<Entity> = shown
        .iter()
        .copied()
        .filter(|e| selected.contains(e))
        .collect();
    let share = (OUTLINE_POINTS / outlined.len().max(1)).min(6000);
    let mut out = Vec::new();
    for e in outlined {
        let Some((mesh, model)) = mesh_of(e) else {
            continue;
        };
        let world = |p: Vec3| project(model.transform_point3(p));
        let points: Vec<Pos2> = if share >= 64 {
            let step = (mesh.positions.len() / share).max(1);
            mesh.positions
                .iter()
                .step_by(step)
                .filter_map(|&p| world(Vec3::from(p)))
                .collect()
        } else {
            let (lo, hi) = (mesh.min, mesh.max);
            (0..8)
                .filter_map(|k| {
                    world(Vec3::new(
                        if k & 1 == 0 { lo.x } else { hi.x },
                        if k & 2 == 0 { lo.y } else { hi.y },
                        if k & 4 == 0 { lo.z } else { hi.z },
                    ))
                })
                .collect()
        };
        let hull = convex_hull(points);
        if hull.len() >= 3 {
            out.push(hull);
        }
    }
    out
}

/// Andrew's monotone chain: the outline of a shape's projected points.
fn convex_hull(mut points: Vec<Pos2>) -> Vec<Pos2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup_by(|a, b| a.distance(*b) < 0.01);
    if points.len() < 3 {
        return points;
    }
    let cross = |o: Pos2, a: Pos2, b: Pos2| (a - o).x * (b - o).y - (a - o).y * (b - o).x;
    let mut hull: Vec<Pos2> = Vec::with_capacity(points.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &Pos2>> = if pass == 0 {
            Box::new(points.iter())
        } else {
            Box::new(points.iter().rev())
        };
        for &p in iter {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HandleKind {
    Move,
    Rotate,
    Scale,
    /// The box in the middle: scales evenly.
    ScaleAll,
    /// A square between two move arrows: moves in their plane (`axis`: the third, its normal).
    MovePlane,
    /// The square in the middle of the move tool: moves in the view's plane.
    MoveView,
}

/// A gizmo handle: what it does, along which axis, and the polyline the pointer grabs.
struct Handle {
    kind: HandleKind,
    axis: usize,
    /// The axis in the world.
    dir: Vec3,
    world: Vec<Vec3>,
}

/// Where the gizmo is and which way its axes point.
#[derive(Clone, Copy)]
struct GizmoFrame {
    pivot: Vec3,
    /// The move and rotate axes (world, or the active entity's).
    axes: Quat,
    /// The scale axes: always the active entity's.
    scale_axes: Quat,
}

/// One entity being dragged: its world matrix, its local transform and its parent's matrix
/// when the drag started.
#[derive(Clone, Copy)]
struct Start {
    entity: Entity,
    world: Mat4,
    local: Transform,
    parent: Mat4,
}

/// What a drag does to the selection.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Move(Vec3),
    /// A rotation around the pivot.
    Rotate(Quat),
    /// A factor along one local axis (and, around a shared centre, the world direction it has).
    Scale {
        axis: usize,
        dir: Vec3,
        factor: f32,
    },
    ScaleAll(f32),
}

/// A spline's point being dragged: whose, which.
#[derive(Clone, Copy)]
struct SplineDrag {
    entity: Entity,
    point: usize,
}

/// How a spline and its points are drawn in the Scene view.
const SPLINE: Color32 = Color32::from_rgb(240, 175, 80);

#[derive(Clone)]
struct GizmoDrag {
    kind: HandleKind,
    axis: usize,
    dir: Vec3,
    start_pointer: Pos2,
    pivot: Vec3,
    /// The axis on screen, normalised, and how many world units one point along it is.
    screen_dir: Vec2,
    units_per_point: f32,
    starts: Vec<Start>,
    /// Vertex snapping (V): the vertex of the selection that follows the pointer.
    vertex: Option<Vec3>,
    /// Several entities around a shared centre also move apart when scaled.
    spread: bool,
    /// Moving in a plane: its normal, and where the pointer's ray met it when grabbed.
    plane: Option<(Vec3, Vec3)>,
}

/// Where the pointer's ray at `p` meets the plane through `point` with normal `normal`
/// (`None` seen edge on, or behind).
fn ray_plane(view: &Proj, p: Pos2, point: Vec3, normal: Vec3) -> Option<Vec3> {
    let (origin, dir) = view.ray(p);
    let denom = dir.dot(normal);
    if denom.abs() < 1e-4 {
        return None;
    }
    let t = (point - origin).dot(normal) / denom;
    (t > 0.0).then(|| origin + dir * t)
}

/// Whether `p` is inside the polygon `poly` (its corners in order, closed or not).
fn inside_polygon(poly: &[Pos2], p: Pos2) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}

/// Which way a rotation ring turns on screen where it's grabbed (at `grab`): the tangent of
/// its positive rotation at the nearest point of the ring, on screen. Seen edge on, across
/// the ring's line.
fn ring_tangent(view: &Proj, pivot: Vec3, h: &Handle, grab: Pos2) -> Vec2 {
    let nearest = h
        .world
        .iter()
        .filter_map(|&w| view.project(w).map(|s| (w, s.distance_sq(grab))))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(w, _)| w);
    let Some(on_ring) = nearest else {
        return vec2(1.0, -1.0).normalized();
    };
    let radial = on_ring - pivot;
    // Turning `radial` a little around the axis moves it along axis × radial.
    let tangent = h.dir.cross(radial).normalize_or_zero() * radial.length() * 0.2;
    match (view.project(on_ring), view.project(on_ring + tangent)) {
        (Some(a), Some(b)) if a.distance(b) > 0.5 => (b - a).normalized(),
        // Edge on: the ring is a line; dragging across it turns it.
        (Some(a), _) => {
            let c = view.project(pivot).unwrap_or(a);
            let out = a - c;
            if out.length() > 0.5 {
                vec2(-out.y, out.x).normalized()
            } else {
                vec2(1.0, -1.0).normalized()
            }
        }
        _ => vec2(1.0, -1.0).normalized(),
    }
}

/// `v` to the nearest multiple of `step`.
fn snap(v: f32, step: f32) -> f32 {
    if step > 0.0 {
        (v / step).round() * step
    } else {
        v
    }
}

/// Applies `op` to the entities as they were when the drag started.
fn apply_op(scene: &mut Scene, starts: &[Start], pivot: Vec3, op: Op, spread: bool) {
    for s in starts {
        let (_, rot, pos) = s.world.to_scale_rotation_translation();
        let (_, parent_rot, _) = s.parent.to_scale_rotation_translation();
        let parent_inv = s.parent.inverse();
        let mut t = s.local;
        match op {
            Op::Move(delta) => t.position = parent_inv.transform_point3(pos + delta),
            Op::Rotate(r) => {
                t.rotation = (parent_rot.inverse() * r * rot).normalize();
                t.position = parent_inv.transform_point3(pivot + r * (pos - pivot));
            }
            Op::Scale { axis, dir, factor } => {
                t.scale[axis] = s.local.scale[axis] * factor;
                if spread {
                    let along = (pos - pivot).dot(dir);
                    t.position = parent_inv.transform_point3(pos + dir * along * (factor - 1.0));
                }
            }
            Op::ScaleAll(factor) => {
                t.scale = s.local.scale * factor;
                if spread {
                    t.position = parent_inv.transform_point3(pivot + (pos - pivot) * factor);
                }
            }
        }
        scene.set_transform(s.entity, t);
    }
}

/// What the Scene view asks the editor to do.
pub enum ViewAction {
    Frame,
    /// An asset dropped on the view: where it landed on the ground (or in front of the
    /// camera) and the entity under the pointer.
    Drop {
        asset: PathBuf,
        at: Vec3,
        /// The surface's normal there (models and prefabs stand on it).
        up: Vec3,
        on: Option<Entity>,
    },
}

#[derive(Default)]
pub struct SceneView {
    pub camera: EditorCamera,
    pub options: ViewOptions,
    /// A model or prefab being dragged over the view: its file, and it in a scene of its own
    /// (its top entity moved to where it would land), drawn with the scene.
    ghost: Option<(PathBuf, Scene, Quat)>,
    drag: Option<GizmoDrag>,
    /// What the view shows: lit, or one part of it (albedo, normals, lighting…).
    pub debug_view: umbara_render::DebugView,
    /// A selected spline's point being dragged.
    spline_drag: Option<SplineDrag>,
    /// Where a selection rectangle started.
    marquee: Option<Pos2>,
    /// Shift+F: the camera keeps the selection in the middle until it pans or flies.
    pub follow: bool,
    /// The camera before 2D mode, to go back to.
    before_2d: Option<EditorCamera>,
    /// How fast the mouse turns the camera, and the wheel zooms (Preferences).
    pub look_sensitivity: f32,
    pub zoom_speed: f32,
    /// SMAA on the Scene view (Preferences); off, none.
    pub smaa: bool,
    /// When the flying speed last changed, to show it for a moment.
    speed_shown: Option<f64>,
    /// Where it was drawn last, on screen.
    pub rect: Option<Rect>,
    /// The scene's navmesh, drawn over it (Window > Navigation open), and the paths agents
    /// are walking (playing).
    pub navmesh: Option<std::sync::Arc<umbara_nav::NavMesh>>,
    pub nav_paths: Vec<Vec<Vec3>>,
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 < 1e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Shows a rendered target, or says why there is none.
fn show_image(ui: &Ui, rect: Rect, tex: Option<egui::TextureId>) {
    match tex {
        Some(id) => {
            ui.painter().image(
                id,
                rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            ui.painter().rect_filled(rect, 0.0, Color32::from_gray(20));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "No GPU renderer",
                egui::FontId::proportional(14.0),
                Color32::from_gray(160),
            );
        }
    }
}

fn pixels(ui: &Ui, rect: Rect) -> [u32; 2] {
    let ppp = ui.ctx().pixels_per_point();
    [
        (rect.width() * ppp).round().max(1.0) as u32,
        (rect.height() * ppp).round().max(1.0) as u32,
    ]
}

/// The world box of `e`: its mesh's bounds, or a point at its position.
fn world_bounds(scene: &Scene, e: Entity, assets: &mut Assets) -> (Vec3, Vec3) {
    let m = scene.global_matrix(e);
    match assets.mesh(scene, e) {
        Some(mesh) => {
            let corners = (0..8).map(|i| {
                let pick = |bit: usize, axis: usize| {
                    if i & bit == 0 {
                        mesh.min[axis]
                    } else {
                        mesh.max[axis]
                    }
                };
                m.transform_point3(Vec3::new(pick(1, 0), pick(2, 1), pick(4, 2)))
            });
            corners.fold(
                (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                |(lo, hi), c| (lo.min(c), hi.max(c)),
            )
        }
        None => {
            let p = m.transform_point3(Vec3::ZERO);
            (p, p)
        }
    }
}

impl SceneView {
    /// The view as it shows now, at `size` pixels, read back (an agent's screenshot): the
    /// world from the editor's camera, lit, with its ground grid, as the user sees it (not the
    /// icons, handles and outlines drawn over it). Drawn a few times first, so temporal effects
    /// settle. `None` when it can't be read back.
    pub fn capture(
        &self,
        scene: &Scene,
        vis: &Visibility,
        assets: &mut Assets,
        gpu: &mut Gpu,
        size: [u32; 2],
    ) -> Option<umbara_assets::ImageData> {
        let size = [size[0].max(1), size[1].max(1)];
        let mut target = Target::new(&gpu.state.device, size);
        let mut state = FrameState::at(0.0);
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(size[0] as f32, size[1] as f32));
        let view = self.camera.proj(rect);
        for _ in 0..8 {
            let mut cam = scene_camera_draw(
                scene,
                assets,
                &mut state,
                &self.camera,
                &view,
                vis,
                1.0 / 60.0,
                None,
                self.smaa,
            );
            debug_look(&mut cam.view, self.debug_view);
            let gz = self.options.gizmos;
            if gz.show && gz.reflection_probes {
                cam.items.extend(probe_balls(scene, vis));
            }
            frame::draw(
                &mut gpu.renderer,
                &mut target,
                &mut state,
                std::slice::from_ref(&cam),
            );
        }
        // Drawn before it's read (the read waits only a few seconds).
        gpu.finish(CAPTURE_WAIT);
        gpu.renderer.read_pixels(&target)
    }

    /// Where a point of the world shows in the view as it was drawn last (none: behind the
    /// camera, or not drawn yet).
    pub fn screen_point(&self, world: Vec3) -> Option<Pos2> {
        self.camera.proj(self.rect?).project(world)
    }

    pub fn new(camera: EditorCamera, options: ViewOptions) -> Self {
        SceneView {
            camera,
            options,
            look_sensitivity: 1.0,
            smaa: true,
            zoom_speed: 1.0,
            ..Default::default()
        }
    }

    /// Points the camera at `entities`, far enough to see all of them.
    pub fn frame(&mut self, scene: &Scene, entities: &[Entity], assets: &mut Assets) {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for &e in entities {
            for d in scene.subtree(e) {
                let (a, b) = world_bounds(scene, d, assets);
                lo = lo.min(a);
                hi = hi.max(b);
            }
        }
        if lo.x > hi.x {
            return;
        }
        self.camera.pivot = (lo + hi) * 0.5;
        // Far enough for the bounds' sphere to fill the view's height, with a little room.
        let radius = (hi - lo).length() * 0.5;
        let half = (self.camera.fov * 0.5).to_radians().clamp(0.05, 1.5);
        self.camera.distance = (radius / half.sin() * 1.15).max(2.0);
    }

    /// Ctrl+Alt+F: puts the entities where the camera looks (its pivot).
    pub fn move_to_view(&self, scene: &mut Scene, entities: &[Entity]) {
        for &e in entities {
            let parent = scene
                .parent(e)
                .map_or(Mat4::IDENTITY, |p| scene.global_matrix(p));
            let mut t = scene.transform(e);
            t.position = parent.inverse().transform_point3(self.camera.pivot);
            scene.set_transform(e, t);
        }
    }

    /// Ctrl+Shift+F: puts the entities where the camera is, looking where it looks.
    pub fn align_with_view(&self, scene: &mut Scene, entities: &[Entity]) {
        for &e in entities {
            let parent = scene
                .parent(e)
                .map_or(Mat4::IDENTITY, |p| scene.global_matrix(p));
            let (_, parent_rot, _) = parent.to_scale_rotation_translation();
            let mut t = scene.transform(e);
            t.position = parent.inverse().transform_point3(self.camera.position());
            t.rotation = (parent_rot.inverse() * self.camera.rotation()).normalize();
            scene.set_transform(e, t);
        }
    }

    /// The 2D button (and the 2 key): an orthographic view down -Z, and back.
    pub fn toggle_2d(&mut self) {
        if self.camera.two_d {
            let before = self.before_2d.take().unwrap_or(self.camera);
            self.camera = EditorCamera {
                pivot: self.camera.pivot,
                distance: self.camera.distance,
                two_d: false,
                ..before
            };
        } else {
            self.before_2d = Some(self.camera);
            self.camera.two_d = true;
        }
    }

    /// The selected spline's curve and its points: a point dragged moves along the ground
    /// (Shift: up and down; Ctrl: a new point after it, dragged). Whether a point is held (the
    /// rest of the view's dragging waits).
    fn spline_ui(
        &mut self,
        ui: &Ui,
        resp: &egui::Response,
        view: &Proj,
        scene: &mut Scene,
        selection: &Selection,
        alt: bool,
    ) -> bool {
        use umbara_scene::spline::Spline;
        let mut held = false;
        if let Some(e) = selection.primary().filter(|&e| scene.contains(e))
            && let Some(mut spline) = scene.get::<Spline>(e)
            && self.options.gizmos.show
        {
            let m = scene.global_matrix(e);
            let sampled = spline.sampled();
            let steps = ((sampled.length / 0.5).ceil() as usize).clamp(2, 4000);
            let mut last = None;
            for i in 0..=steps {
                let d = sampled.length * i as f32 / steps as f32;
                let w = m.transform_point3(sampled.frame(d).position);
                if let Some(a) = last
                    && let Some((a, b)) = view.segment(a, w)
                {
                    ui.painter().line_segment([a, b], Stroke::new(2.0, SPLINE));
                }
                last = Some(w);
            }
            let pointer = ui.input(|i| i.pointer.hover_pos());
            let dragged = self.spline_drag.filter(|d| d.entity == e).map(|d| d.point);
            let mut near = None;
            for (i, p) in spline.points.iter().enumerate() {
                let Some(at) = view.project(m.transform_point3(p.position)) else {
                    continue;
                };
                let hot = dragged == Some(i) || pointer.is_some_and(|q| q.distance(at) < 8.0);
                let r = Rect::from_center_size(at, vec2(9.0, 9.0));
                ui.painter()
                    .rect_filled(r, 1.0, if hot { Color32::WHITE } else { SPLINE });
                ui.painter().rect_stroke(
                    r,
                    1.0,
                    Stroke::new(1.0, Color32::from_black_alpha(160)),
                    egui::StrokeKind::Outside,
                );
                if let Some(o) = ui.input(|i| i.pointer.press_origin())
                    && o.distance(at) < 8.0
                    && near.is_none_or(|(_, d)| o.distance(at) < d)
                {
                    near = Some((i, o.distance(at)));
                }
            }
            if resp.drag_started_by(PointerButton::Primary)
                && !alt
                && let Some((mut i, _)) = near
            {
                if ui.input(|i| i.modifiers.command) {
                    let copy = spline.points[i];
                    spline.points.insert(i + 1, copy);
                    scene.insert(e, spline);
                    i += 1;
                }
                self.spline_drag = Some(SplineDrag {
                    entity: e,
                    point: i,
                });
            }
        }
        if let Some(d) = self.spline_drag {
            held = true;
            let spline = scene
                .contains(d.entity)
                .then(|| scene.get::<Spline>(d.entity))
                .flatten()
                .filter(|s| d.point < s.points.len());
            match spline {
                Some(mut spline) if ui.input(|i| i.pointer.primary_down()) => {
                    if let Some(p) = ui.ctx().pointer_interact_pos() {
                        let m = scene.global_matrix(d.entity);
                        let now = m.transform_point3(spline.points[d.point].position);
                        let hit = if ui.input(|i| i.modifiers.shift) {
                            // Up and down: on the upright plane facing the camera.
                            let (_, look) = view.ray(p);
                            let facing = Vec3::new(look.x, 0.0, look.z).normalize_or(Vec3::Z);
                            ray_plane(view, p, now, facing).map(|h| Vec3::new(now.x, h.y, now.z))
                        } else {
                            ray_plane(view, p, now, Vec3::Y)
                        };
                        if let Some(w) = hit {
                            spline.points[d.point].position = m.inverse().transform_point3(w);
                            scene.insert(d.entity, spline);
                        }
                    }
                }
                _ => {
                    self.spline_drag = None;
                    held = false;
                }
            }
        }
        held
    }

    fn gizmo_frame(&self, scene: &Scene, tops: &[Entity], primary: Entity) -> GizmoFrame {
        let (_, rot, pos) = scene.global_matrix(primary).to_scale_rotation_translation();
        let pivot = match self.options.pivot {
            PivotMode::Pivot => pos,
            PivotMode::Center => {
                let sum: Vec3 = tops
                    .iter()
                    .map(|&e| scene.global_matrix(e).transform_point3(Vec3::ZERO))
                    .sum();
                sum / tops.len().max(1) as f32
            }
        };
        let axes = match self.options.space {
            Space::Global => Quat::IDENTITY,
            Space::Local => rot,
        };
        GizmoFrame {
            pivot,
            axes,
            scale_axes: rot,
        }
    }

    /// The handles' size (the Gizmos menu's Handle Size).
    fn handle_scale(&self) -> f32 {
        self.options.gizmos.handle_size.clamp(0.25, 4.0)
    }

    fn handles(&self, f: GizmoFrame, tool: Tool, view: &Proj) -> Vec<Handle> {
        let size = view.units_per_point(f.pivot) * 90.0 * self.handle_scale();
        let mut out = Vec::new();
        let arrows = |out: &mut Vec<Handle>, kind: HandleKind, rot: Quat| {
            for (axis, a) in AXES.iter().enumerate() {
                let dir = rot * *a;
                out.push(Handle {
                    kind,
                    axis,
                    dir,
                    world: vec![f.pivot, f.pivot + dir * size],
                });
            }
        };
        let rings = |out: &mut Vec<Handle>, radius: f32| {
            for (axis, a) in AXES.iter().enumerate() {
                let (u, v) = match axis {
                    0 => (Vec3::Y, Vec3::Z),
                    1 => (Vec3::Z, Vec3::X),
                    _ => (Vec3::X, Vec3::Y),
                };
                let (u, v) = (f.axes * u, f.axes * v);
                out.push(Handle {
                    kind: HandleKind::Rotate,
                    axis,
                    dir: f.axes * *a,
                    world: (0..=48)
                        .map(|k| {
                            let ang = k as f32 / 48.0 * std::f32::consts::TAU;
                            f.pivot + (u * ang.cos() + v * ang.sin()) * radius
                        })
                        .collect(),
                });
            }
        };
        let center = |out: &mut Vec<Handle>| {
            out.push(Handle {
                kind: HandleKind::ScaleAll,
                axis: 3,
                dir: Vec3::ONE.normalize(),
                world: vec![f.pivot],
            });
        };
        // Squares between each pair of arrows, set back from the centre, on the camera's side
        // of each axis (so all three face the view).
        let to_camera = if view.orthographic {
            view.rotation * Vec3::Z
        } else {
            view.view.inverse().w_axis.truncate() - f.pivot
        };
        let toward = |a: Vec3| if a.dot(to_camera) < 0.0 { -a } else { a };
        let planes = |out: &mut Vec<Handle>| {
            let (near, far) = (size * 0.2, size * 0.42);
            for (axis, (u, v)) in [(Vec3::Y, Vec3::Z), (Vec3::X, Vec3::Z), (Vec3::X, Vec3::Y)]
                .into_iter()
                .enumerate()
            {
                let (u, v) = (toward(f.axes * u), toward(f.axes * v));
                let corner = |a: f32, b: f32| f.pivot + u * a + v * b;
                out.push(Handle {
                    kind: HandleKind::MovePlane,
                    axis,
                    dir: f.axes * AXES[axis],
                    world: vec![
                        corner(near, near),
                        corner(far, near),
                        corner(far, far),
                        corner(near, far),
                        corner(near, near),
                    ],
                });
            }
        };
        match tool {
            Tool::Hand => {}
            Tool::Move => {
                arrows(&mut out, HandleKind::Move, f.axes);
                planes(&mut out);
                out.push(Handle {
                    kind: HandleKind::MoveView,
                    axis: 3,
                    dir: view.rotation * Vec3::NEG_Z,
                    world: vec![f.pivot],
                });
            }
            Tool::Rotate => rings(&mut out, size * 0.85),
            Tool::Scale => {
                arrows(&mut out, HandleKind::Scale, f.scale_axes);
                center(&mut out);
            }
            Tool::Transform => {
                arrows(&mut out, HandleKind::Move, f.axes);
                planes(&mut out);
                rings(&mut out, size * 1.15);
                center(&mut out);
            }
        }
        out
    }

    /// The handle under the pointer, if any: the centre box first, then a plane's square,
    /// then the nearest line.
    fn hit(handles: &[Handle], view: &Proj, p: Pos2) -> Option<usize> {
        for (i, h) in handles.iter().enumerate() {
            if matches!(h.kind, HandleKind::ScaleAll | HandleKind::MoveView)
                && let Some(c) = h.world.first().and_then(|&w| view.project(w))
                && c.distance(p) < 8.0
            {
                return Some(i);
            }
        }
        for (i, h) in handles.iter().enumerate() {
            if h.kind == HandleKind::MovePlane {
                let quad: Vec<Pos2> = h.world.iter().filter_map(|&w| view.project(w)).collect();
                if quad.len() == h.world.len() && inside_polygon(&quad, p) {
                    return Some(i);
                }
            }
        }
        let mut best: Option<(usize, f32)> = None;
        for (i, h) in handles.iter().enumerate() {
            if matches!(
                h.kind,
                HandleKind::ScaleAll | HandleKind::MoveView | HandleKind::MovePlane
            ) {
                continue;
            }
            // Arrows are grabbed along a generous band, and anywhere around their tip (where
            // the eye goes); rings a little more tightly, as they cross each other.
            let arrow = matches!(h.kind, HandleKind::Move | HandleKind::Scale);
            let reach = if arrow { 12.0 } else { 9.0 };
            if arrow && let Some(tip) = h.world.last().and_then(|&w| view.project(w)) {
                let d = tip.distance(p);
                if d < 16.0 {
                    // As close as can be: the tip wins over a line passing by.
                    let d = d * 0.25;
                    if best.is_none_or(|(_, bd)| d < bd) {
                        best = Some((i, d));
                    }
                }
            }
            for w in h.world.windows(2) {
                if let Some((a, b)) = view.segment(w[0], w[1]) {
                    let d = dist_to_segment(p, a, b);
                    if d < reach && best.is_none_or(|(_, bd)| d < bd) {
                        best = Some((i, d));
                    }
                }
            }
        }
        best.map(|(i, _)| i)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        scene: &mut Scene,
        selection: &mut Selection,
        tool: Tool,
        vis: &Visibility,
        assets: &mut Assets,
        mut gpu: Option<&mut Gpu>,
    ) -> Option<ViewAction> {
        let t = Tokens::get(ui.ctx());
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.rect = Some(rect);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
        ui.set_clip_rect(rect);
        let tops: Vec<Entity> = selection
            .tops(scene)
            .into_iter()
            .filter(|&e| !vis.is_hidden(scene, e))
            .collect();
        if self.follow && !tops.is_empty() {
            let sum: Vec3 = tops
                .iter()
                .map(|&e| scene.global_matrix(e).transform_point3(Vec3::ZERO))
                .sum();
            self.camera.pivot = sum / tops.len() as f32;
        }
        self.navigate(ui, &resp, rect, tool);
        let view = self.camera.proj(rect);
        self.update_ghost(ui, &resp, &view, scene, vis, assets);

        // The world, lit as the game will be, with the ground grid.
        let px = pixels(ui, rect);
        let dt = ui.ctx().input(|i| i.stable_dt);
        let tex = gpu.as_deref_mut().and_then(|g| {
            let _s = umbara_assets::profile::scope("Scene View");
            let mut cam = scene_camera_draw(
                scene,
                assets,
                &mut g.frames[SCENE_SLOT],
                &self.camera,
                &view,
                vis,
                dt,
                self.ghost.as_ref().map(|(_, s, _)| s),
                self.smaa,
            );
            debug_look(&mut cam.view, self.debug_view);
            // Reflection probes: a mirror ball at each, showing what it reflects.
            let gz = self.options.gizmos;
            if gz.show && gz.reflection_probes {
                cam.items.extend(probe_balls(scene, vis));
            }
            let tex = g.draw(SCENE_SLOT, px, std::slice::from_ref(&cam));
            g.scene_drawn = Some((cam, px));
            tex
        });
        let ppp = ui.ctx().pixels_per_point();
        show_image(ui, rect, tex);

        // Icons of cameras and lights, and cameras' frustums.
        let shown: Vec<Entity> = scene
            .walk()
            .into_iter()
            .filter(|&e| scene.active_in_hierarchy(e) && !vis.is_hidden(scene, e))
            .collect();
        // Looked up for each entity shown: a set, however much is selected.
        let selected_set: umbara_scene::EntitySet = selection.as_slice().iter().copied().collect();
        // Colliders: the selection's, or all of them (physics debug).
        let g = self.options.gizmos;
        // What the game's scripts drew (Debug), with the gizmos.
        if g.show {
            for l in debug_lines(ui.ctx()).iter() {
                if let Some((a, b)) = view.segment(l.from, l.to) {
                    ui.painter()
                        .line_segment([a, b], Stroke::new(1.5, debug_color(l.color)));
                }
            }
        }
        for &e in &shown {
            let selected = selected_set.contains(&e);
            if !g.show || (!selected && !g.all_colliders) {
                continue;
            }
            let color = if selected {
                COLLIDER
            } else {
                COLLIDER.gamma_multiply(0.55)
            };
            let m = scene.global_matrix(e);
            if let Some(c) = scene
                .get::<umbara_scene::components::Collider>(e)
                .filter(|c| c.enabled)
            {
                if c.shape == umbara_scene::components::ColliderShape::Optimized {
                    // Its shell around its meshes and its children's.
                    let to_local = m.inverse();
                    let meshes: Vec<_> = umbara_physics::tree_parts(scene, e, c.mesh_layers)
                        .into_iter()
                        .filter_map(|d| {
                            Some((assets.mesh(scene, d)?, to_local * scene.global_matrix(d)))
                        })
                        .collect();
                    let edges = optimized_edges(&meshes, c.parts, c.faces);
                    let m = m * Mat4::from_translation(c.center);
                    for [a, b] in edges.iter() {
                        if let Some((a, b)) =
                            view.segment(m.transform_point3(*a), m.transform_point3(*b))
                        {
                            ui.painter().line_segment([a, b], Stroke::new(1.2, color));
                        }
                    }
                } else {
                    let mesh = assets.mesh(scene, e);
                    paint_collider(ui, &view, m, &c, mesh.as_deref(), color);
                }
            }
            if let Some(c) = scene
                .get::<umbara_scene::components::CharacterController>(e)
                .filter(|c| c.enabled)
            {
                let r = c.radius;
                let h = c.height.max(2.0 * r);
                paint_capsule(ui, &view, m, c.center, r, h * 0.5 - r, color);
            }
        }
        if let Some(mesh) = &self.navmesh {
            paint_navmesh(ui, &view, mesh);
        }
        for path in &self.nav_paths {
            for w in path.windows(2) {
                let up = Vec3::Y * 0.1;
                if let Some((a, b)) = view.segment(w[0] + up, w[1] + up) {
                    ui.painter()
                        .line_segment([a, b], Stroke::new(2.0, Color32::from_rgb(250, 220, 60)));
                }
            }
        }
        for &e in &shown {
            let m = scene.global_matrix(e);
            let pos = m.transform_point3(Vec3::ZERO);
            let selected = selected_set.contains(&e);
            if !g.show {
                break;
            }
            // Realtime GI volumes: their box, turned and scaled with them.
            if g.reflection_probes
                && let Some(v) = scene.get::<umbara_scene::components::RealtimeGiVolume>(e)
            {
                let color = if selected {
                    SELECTION
                } else {
                    Color32::from_rgb(232, 196, 92)
                };
                paint_box(
                    ui,
                    &view,
                    m,
                    Vec3::ZERO,
                    v.size * 0.5,
                    Stroke::new(1.2, color),
                );
            }
            // Navigation: areas' and obstacles' boxes, links' arcs.
            if g.volumes {
                use umbara_scene::navigation::{NavArea, NavLink, NavObstacle};
                if let Some(a) = scene.get::<NavArea>(e).filter(|a| a.enabled) {
                    let color = if selected {
                        SELECTION
                    } else if a.walkable {
                        Color32::from_rgb(230, 150, 60)
                    } else {
                        Color32::from_rgb(220, 70, 70)
                    };
                    paint_box(
                        ui,
                        &view,
                        m,
                        Vec3::ZERO,
                        a.size * 0.5,
                        Stroke::new(1.2, color),
                    );
                }
                if let Some(o) = scene.get::<NavObstacle>(e).filter(|o| o.enabled) {
                    let color = if selected {
                        SELECTION
                    } else {
                        Color32::from_rgb(220, 90, 140)
                    };
                    paint_box(
                        ui,
                        &view,
                        m,
                        o.center,
                        o.size * 0.5,
                        Stroke::new(1.2, color),
                    );
                }
                if let Some(l) = scene.get::<NavLink>(e).filter(|l| l.enabled) {
                    let color = if selected {
                        SELECTION
                    } else {
                        Color32::from_rgb(250, 220, 60)
                    };
                    let (a, b) = (pos, m.transform_point3(l.end));
                    paint_nav_link(ui, &view, a, b, l.bidirectional, Stroke::new(2.0, color));
                }
            }
            // Occlusion Areas: their box, turned and scaled with them (as the bake reads it).
            if g.reflection_probes
                && let Some(area) = scene.get::<umbara_scene::components::OcclusionArea>(e)
            {
                let color = if selected {
                    SELECTION
                } else {
                    Color32::from_rgb(150, 200, 120)
                };
                paint_box(
                    ui,
                    &view,
                    m,
                    Vec3::ZERO,
                    area.size * 0.5,
                    Stroke::new(1.2, color),
                );
            }
            // Light probe groups: their box and, selected, each probe.
            if g.reflection_probes
                && let Some(group) = scene.get::<umbara_scene::components::LightProbeGroup>(e)
            {
                let color = if selected {
                    SELECTION
                } else {
                    Color32::from_rgb(232, 196, 92)
                };
                paint_box(
                    ui,
                    &view,
                    m,
                    Vec3::ZERO,
                    group.size * 0.5,
                    Stroke::new(1.2, color),
                );
                if selected {
                    let n = group.grid().iter().product::<u32>() as usize;
                    for i in 0..n {
                        if let Some(p) = view.project(m.transform_point3(group.probe_position(i))) {
                            ui.painter().circle_filled(p, 2.5, color);
                        }
                    }
                }
            }
            if g.reflection_probes
                && let Some(probe) = scene
                    .get::<umbara_scene::components::ReflectionProbe>(e)
                    .filter(|p| p.enabled)
            {
                // Axis-aligned, as probes are.
                let (scale, _, center) = m.to_scale_rotation_translation();
                let half = probe.size * scale.abs() * 0.5;
                let color = if selected {
                    SELECTION
                } else {
                    Color32::from_rgb(120, 190, 230)
                };
                paint_box(
                    ui,
                    &view,
                    Mat4::from_translation(center),
                    Vec3::ZERO,
                    half,
                    Stroke::new(1.2, color),
                );
                // Selected: where it has faded in fully (its blend distance inside).
                let inner = half - Vec3::splat(probe.blend_distance.max(0.0));
                if selected && inner.min_element() > 0.0 && probe.blend_distance > 0.0 {
                    paint_box(
                        ui,
                        &view,
                        Mat4::from_translation(center),
                        Vec3::ZERO,
                        inner,
                        Stroke::new(1.0, color.gamma_multiply(0.5)),
                    );
                }
            }
            if g.volumes
                && let Some(v) = scene
                    .get::<umbara_scene::components::Volume>(e)
                    .filter(|v| v.enabled && v.mode == umbara_scene::components::VolumeMode::Local)
            {
                let color = if selected { SELECTION } else { VOLUME };
                paint_volume(ui, &view, m, &v, Stroke::new(1.2, color));
            }
            // Reverb zones: their shape, and selected, where they start fading in.
            if g.volumes
                && let Some(z) = scene
                    .get::<umbara_scene::components::ReverbZone>(e)
                    .filter(|z| z.enabled)
            {
                let color = if selected { SELECTION } else { REVERB };
                paint_shape(
                    ui,
                    &view,
                    m,
                    z.shape,
                    z.size,
                    z.radius,
                    0.0,
                    Stroke::new(1.2, color),
                );
                if selected && z.blend_distance > 0.0 {
                    let s = Stroke::new(1.0, REVERB.gamma_multiply(0.5));
                    paint_shape(ui, &view, m, z.shape, z.size, z.radius, z.blend_distance, s);
                }
            }
            // A selected spatial sound's reach: full volume inside, silent outside.
            if g.light_ranges
                && selected
                && let Some(a) = scene
                    .get::<umbara_scene::components::AudioSource>(e)
                    .filter(|a| a.enabled && a.spatial)
            {
                let s = Stroke::new(1.0, Color32::from_rgb(110, 200, 190).gamma_multiply(0.7));
                for r in [a.min_distance, a.max_distance] {
                    for (u, v) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
                        polyline(
                            ui,
                            &view,
                            Mat4::IDENTITY,
                            &ring(pos, u, v, r.max(0.01), 48),
                            s,
                        );
                    }
                }
            }
            if g.light_ranges
                && selected
                && let Some(light) = scene.get::<Light>(e).filter(|l| l.enabled)
            {
                paint_light_range(ui, &view, m, &light);
            }
            if let Some(cam) = scene.get::<Camera>(e) {
                let color = if selected {
                    SELECTION
                } else {
                    Color32::from_gray(225)
                };
                if g.camera_frustums {
                    paint_frustum(ui, &view, m, &cam, color);
                }
                if let Some(p) = view.project(pos).filter(|_| g.icons) {
                    icons::paint(
                        ui,
                        Rect::from_center_size(p, vec2(22.0, 22.0)),
                        "video",
                        20.0,
                        color,
                    );
                }
            }
            if let Some(light) = scene.get::<Light>(e) {
                let color = if selected {
                    SELECTION
                } else {
                    Color32::from_rgb(250, 214, 100)
                };
                let icon = if light.kind == LightKind::Directional {
                    let dir = m.transform_vector3(Vec3::NEG_Z).normalize_or(Vec3::NEG_Y);
                    let len = view.units_per_point(pos) * 60.0;
                    if g.icons
                        && let Some((a, b)) = view.segment(pos, pos + dir * len)
                    {
                        ui.painter()
                            .line_segment([a, b], Stroke::new(1.5, color.gamma_multiply(0.8)));
                    }
                    "sun"
                } else {
                    "lightbulb"
                };
                if let Some(p) = view.project(pos).filter(|_| g.icons) {
                    icons::paint(
                        ui,
                        Rect::from_center_size(p, vec2(24.0, 24.0)),
                        icon,
                        22.0,
                        color,
                    );
                }
            }
        }

        // The selection's outlines: the hull of each mesh on screen.
        let mut mesh_of = |e| Some((assets.mesh(scene, e)?, scene.global_matrix(e)));
        for hull in outlines(&shown, &selected_set, &mut mesh_of, &|p| view.project(p)) {
            ui.painter()
                .add(egui::Shape::closed_line(hull, Stroke::new(2.0, SELECTION)));
        }

        // Gizmo.
        let pointer = ui.ctx().pointer_hover_pos().filter(|p| rect.contains(*p));
        let (ctrl, shift, alt) =
            ui.input(|i| (i.modifiers.command, i.modifiers.shift, i.modifiers.alt));
        let typing = ui.ctx().egui_wants_keyboard_input();
        let vertex_mode = !typing
            && ui.input(|i| i.key_down(Key::V))
            && matches!(tool, Tool::Move | Tool::Transform);
        let primary = selection.primary().filter(|_| !tops.is_empty());
        let gizmo = match (primary, tops.is_empty()) {
            (Some(p), false) if scene.contains(p) => {
                let f = self.gizmo_frame(scene, &tops, p);
                Some((f, self.handles(f, tool, &view)))
            }
            _ => None,
        };
        let hovered = match (&gizmo, &self.drag, pointer) {
            (_, Some(_), _) => None,
            (Some((_, h)), None, Some(p)) if !vertex_mode => Self::hit(h, &view, p),
            _ => None,
        };
        let active = self.drag.as_ref().map(|d| (d.kind, d.axis)).or_else(|| {
            let h = gizmo.as_ref()?.1.get(hovered?)?;
            Some((h.kind, h.axis))
        });
        if let Some((f, handles)) = &gizmo
            && !vertex_mode
        {
            // Lines, tips and boxes grow with the handles (not quite as much).
            let k = self.handle_scale().sqrt();
            for h in handles {
                let lit = active == Some((h.kind, h.axis));
                let color = match (lit, h.kind) {
                    (true, _) => HOVERED_AXIS,
                    (false, HandleKind::ScaleAll | HandleKind::MoveView) => CENTER_HANDLE,
                    (false, _) => AXIS_COLORS[h.axis.min(2)],
                };
                if h.kind == HandleKind::MoveView {
                    if let Some(c) = view.project(f.pivot) {
                        ui.painter().rect_stroke(
                            Rect::from_center_size(c, vec2(12.0, 12.0) * k),
                            1.5,
                            Stroke::new(1.8 * k, color),
                            egui::StrokeKind::Middle,
                        );
                    }
                    continue;
                }
                if h.kind == HandleKind::MovePlane {
                    let quad: Vec<Pos2> = h
                        .world
                        .iter()
                        .take(4)
                        .filter_map(|&w| view.project(w))
                        .collect();
                    if quad.len() == 4 {
                        ui.painter().add(egui::Shape::convex_polygon(
                            quad.clone(),
                            color.gamma_multiply(if lit { 0.55 } else { 0.3 }),
                            Stroke::new(1.2 * k, color),
                        ));
                    }
                    continue;
                }
                if h.kind == HandleKind::ScaleAll {
                    if let Some(c) = view.project(f.pivot) {
                        ui.painter().rect_filled(
                            Rect::from_center_size(c, vec2(11.0, 11.0) * k),
                            1.5,
                            color,
                        );
                    }
                    continue;
                }
                let points: Vec<Pos2> = h.world.iter().filter_map(|&w| view.project(w)).collect();
                if points.len() < 2 {
                    continue;
                }
                ui.painter().add(egui::Shape::line(
                    points.clone(),
                    Stroke::new(2.5 * k, color),
                ));
                if let (Some(&a), Some(&b)) = (points.first(), points.last())
                    && h.kind != HandleKind::Rotate
                {
                    let dir = (b - a).normalized();
                    if h.kind == HandleKind::Move {
                        let side = vec2(-dir.y, dir.x) * 5.0 * k;
                        ui.painter().add(egui::Shape::convex_polygon(
                            vec![b + dir * 12.0 * k, b + side, b - side],
                            color,
                            Stroke::NONE,
                        ));
                    } else {
                        ui.painter().rect_filled(
                            Rect::from_center_size(b, vec2(9.0, 9.0) * k),
                            1.0,
                            color,
                        );
                    }
                }
            }
        }

        // Vertex snapping: the selection's vertex nearest the pointer is marked, and dragging
        // it lands it on the nearest vertex of something else.
        let selected_tree: Vec<Entity> = tops.iter().flat_map(|&e| scene.subtree(e)).collect();
        let source_vertex = if vertex_mode && self.drag.is_none() {
            pointer.and_then(|p| nearest_vertex(scene, &selected_tree, &view, p, assets, 1e9))
        } else {
            None
        };
        if let Some((v, _)) = source_vertex
            && let Some(s) = view.project(v)
        {
            ui.painter().rect_stroke(
                Rect::from_center_size(s, vec2(10.0, 10.0)),
                0.0,
                Stroke::new(2.0, HOVERED_AXIS),
                egui::StrokeKind::Middle,
            );
        }

        // A selected spline: its curve, and its points to drag.
        let spline_grab = self.spline_ui(ui, &resp, &view, scene, selection, alt);
        // A selected terrain's brush: painting holds the pointer.
        let brush = crate::terrain_tools::scene_ui(
            ui,
            &resp,
            &view,
            scene,
            selection.primary(),
            assets.db,
            alt,
        );
        let spline_grab = spline_grab || brush.held || brush.over;

        // Starting a drag: a handle, a vertex, or a selection rectangle.
        let mut action = None;
        if resp.drag_started_by(PointerButton::Primary)
            && !alt
            && !spline_grab
            && tool != Tool::Hand
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let starts: Vec<Start> = tops
                .iter()
                .map(|&e| Start {
                    entity: e,
                    world: scene.global_matrix(e),
                    local: scene.transform(e),
                    parent: scene
                        .parent(e)
                        .map_or(Mat4::IDENTITY, |p| scene.global_matrix(p)),
                })
                .collect();
            let spread = starts.len() > 1 && self.options.pivot == PivotMode::Center;
            if vertex_mode && let (Some((f, _)), Some((v, _))) = (&gizmo, source_vertex) {
                self.drag = Some(GizmoDrag {
                    kind: HandleKind::Move,
                    axis: 0,
                    dir: Vec3::X,
                    start_pointer: origin,
                    pivot: f.pivot,
                    screen_dir: vec2(1.0, 0.0),
                    units_per_point: 0.0,
                    starts,
                    vertex: Some(v),
                    spread,
                    plane: None,
                });
            } else if let (Some((f, handles)), Some(i)) = (&gizmo, hovered)
                && let Some(h) = handles.get(i)
            {
                let size = view.units_per_point(f.pivot) * 90.0 * self.handle_scale();
                let (screen_dir, units_per_point) = if h.kind == HandleKind::ScaleAll {
                    (vec2(1.0, -1.0).normalized(), view.units_per_point(f.pivot))
                } else if h.kind == HandleKind::Rotate {
                    (ring_tangent(&view, f.pivot, h, origin), 1.0)
                } else {
                    match (view.project(f.pivot), view.project(f.pivot + h.dir * size)) {
                        (Some(a), Some(b)) if a.distance(b) > 1.0 => {
                            ((b - a).normalized(), size / a.distance(b))
                        }
                        _ => (vec2(1.0, 0.0), 0.01),
                    }
                };
                // A plane: through the pivot, met by the pointer's ray where it was grabbed.
                let plane = matches!(h.kind, HandleKind::MovePlane | HandleKind::MoveView)
                    .then(|| ray_plane(&view, origin, f.pivot, h.dir).map(|hit| (h.dir, hit)))
                    .flatten();
                self.drag = Some(GizmoDrag {
                    kind: h.kind,
                    axis: h.axis,
                    dir: h.dir,
                    start_pointer: origin,
                    pivot: f.pivot,
                    screen_dir,
                    units_per_point,
                    starts,
                    vertex: None,
                    spread,
                    plane,
                });
            } else {
                self.marquee = Some(origin);
            }
        }

        if let Some(d) = self.drag.clone() {
            let alive = d.starts.iter().all(|s| scene.contains(s.entity));
            if !ui.input(|i| i.pointer.primary_down()) || !alive {
                self.drag = None;
            } else if let Some(p) = ui.ctx().pointer_interact_pos() {
                let op = self.drag_op(&d, p, ctrl, scene, &view, &selected_tree, assets);
                if let Some(op) = op {
                    apply_op(scene, &d.starts, d.pivot, op, d.spread);
                }
            }
        } else if let Some(origin) = self.marquee {
            match ui.ctx().pointer_interact_pos() {
                Some(p) if ui.input(|i| i.pointer.primary_down()) => {
                    let r = Rect::from_two_pos(origin, p);
                    ui.painter().rect(
                        r,
                        0.0,
                        t.accent.gamma_multiply(0.15),
                        Stroke::new(1.0, t.accent),
                        egui::StrokeKind::Inside,
                    );
                }
                end => {
                    self.marquee = None;
                    let r = Rect::from_two_pos(origin, end.unwrap_or(origin));
                    let inside = in_rect(scene, &view, r, vis, assets);
                    if !(ctrl || shift) {
                        selection.clear();
                    }
                    for e in inside {
                        selection.add(e);
                    }
                }
            }
        } else if resp.clicked()
            && !brush.over
            && let Some(p) = resp.interact_pointer_pos()
        {
            let picked = pick(scene, &view, p, vis, assets, gpu.as_deref_mut(), rect, ppp);
            match (picked, ctrl, shift) {
                (Some(e), true, _) => selection.toggle(e),
                (Some(e), false, true) => selection.add(e),
                (picked, false, false) => selection.set(picked),
                _ => {}
            }
        }
        if resp.double_clicked() && !selection.is_empty() {
            action = Some(ViewAction::Frame);
        }

        // Assets dragged from the Project panel.
        if resp.dnd_hover_payload::<AssetDrag>().is_some() {
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                0.0,
                Stroke::new(2.0, t.accent),
                egui::StrokeKind::Inside,
            );
        }
        if let Some(payload) = crate::widgets::dropped::<AssetDrag>(&resp)
            && let Some(p) = ui.ctx().pointer_interact_pos()
        {
            self.ghost = None;
            let (at, up) = self.drop_point(&view, p, scene, vis, assets);
            action = Some(ViewAction::Drop {
                asset: payload.0.clone(),
                at,
                up,
                on: pick(scene, &view, p, vis, assets, gpu, rect, ppp),
            });
        }

        if !self.camera.two_d {
            self.orientation_gizmo(ui, rect, &view, &t);
        }
        self.overlay(ui, rect, &t);
        action
    }

    /// Where something dropped at `p` lands, and which way is up there: on the surface of what
    /// the pointer is over (its face's normal up), else on the ground (y = 0), else at the
    /// pivot (the ground behind the camera or too far).
    fn drop_point(
        &self,
        view: &Proj,
        p: Pos2,
        scene: &Scene,
        vis: &Visibility,
        assets: &mut Assets,
    ) -> (Vec3, Vec3) {
        let (origin, dir) = view.ray(p);
        if let Some(hit) = surface_hit(scene, vis, assets, origin, dir) {
            return hit;
        }
        if dir.y < -1e-3 {
            let t = -origin.y / dir.y;
            if t > 0.0 && t < self.camera.distance * 6.0 {
                return (origin + dir * t, Vec3::Y);
            }
        }
        (self.camera.pivot, Vec3::Y)
    }

    /// While a model or prefab is dragged over the view: it, where it would land.
    fn update_ghost(
        &mut self,
        ui: &Ui,
        resp: &egui::Response,
        view: &Proj,
        scene: &Scene,
        vis: &Visibility,
        assets: &mut Assets,
    ) {
        let hovering = resp
            .dnd_hover_payload::<AssetDrag>()
            .map(|p| p.0.clone())
            .filter(|p| {
                matches!(
                    umbara_assets::AssetKind::of(p),
                    umbara_assets::AssetKind::Model | umbara_assets::AssetKind::Prefab
                )
            });
        let (Some(path), Some(p)) = (hovering, ui.ctx().pointer_hover_pos()) else {
            self.ghost = None;
            return;
        };
        if self.ghost.as_ref().is_none_or(|(g, _, _)| *g != path) {
            self.ghost = ghost_scene(&path, assets).map(|s| {
                let base = s
                    .roots()
                    .first()
                    .map_or(Quat::IDENTITY, |&r| s.transform(r).rotation);
                (path.clone(), s, base)
            });
        }
        let (at, up) = self.drop_point(view, p, scene, vis, assets);
        if let Some((_, s, base)) = &mut self.ghost
            && let Some(&top) = s.roots().first()
        {
            let mut t = s.transform(top);
            t.position = at;
            t.rotation = Quat::from_rotation_arc(Vec3::Y, up) * *base;
            s.set_transform(top, t);
        }
    }

    /// What dragging to `p` does.
    #[allow(clippy::too_many_arguments)]
    fn drag_op(
        &self,
        d: &GizmoDrag,
        p: Pos2,
        ctrl: bool,
        scene: &Scene,
        view: &Proj,
        selected_tree: &[Entity],
        assets: &mut Assets,
    ) -> Option<Op> {
        let o = &self.options;
        let delta = p - d.start_pointer;
        if let Some(source) = d.vertex {
            // Onto the nearest vertex of something else, or along the view's plane.
            let others: Vec<Entity> = scene
                .walk()
                .into_iter()
                .filter(|e| !selected_tree.contains(e) && scene.active_in_hierarchy(*e))
                .collect();
            let target = nearest_vertex(scene, &others, view, p, assets, 24.0)
                .map(|(v, _)| v)
                .or_else(|| {
                    let (origin, dir) = view.ray(p);
                    let n = view.rotation * Vec3::NEG_Z;
                    let denom = dir.dot(n);
                    (denom.abs() > 1e-5).then(|| origin + dir * ((source - origin).dot(n) / denom))
                })?;
            return Some(Op::Move(target - source));
        }
        let along = delta.dot(d.screen_dir);
        Some(match d.kind {
            HandleKind::MovePlane | HandleKind::MoveView => {
                let (normal, start) = d.plane?;
                let hit = ray_plane(view, p, d.pivot, normal)?;
                let mut moved = hit - start;
                if ctrl {
                    moved = Vec3::new(
                        snap(moved.x, o.snap_move),
                        snap(moved.y, o.snap_move),
                        snap(moved.z, o.snap_move),
                    );
                }
                Op::Move(moved)
            }
            HandleKind::Move => {
                let mut dist = along * d.units_per_point;
                if ctrl {
                    dist = snap(dist, o.snap_move);
                }
                Op::Move(d.dir * dist)
            }
            HandleKind::Rotate => {
                // Along the ring where it was grabbed: the pointer drags the ring round.
                let mut deg = along * 0.8;
                if ctrl {
                    deg = snap(deg, o.snap_rotate);
                }
                Op::Rotate(Quat::from_axis_angle(d.dir, deg.to_radians()))
            }
            HandleKind::Scale | HandleKind::ScaleAll => {
                let mut factor = 1.0 + along * d.units_per_point / 1.5;
                if d.kind == HandleKind::ScaleAll {
                    factor = 1.0 + along * 0.01;
                }
                if ctrl {
                    factor = 1.0 + snap(factor - 1.0, o.snap_scale);
                }
                let factor = factor.max(0.01);
                if d.kind == HandleKind::ScaleAll {
                    Op::ScaleAll(factor)
                } else {
                    Op::Scale {
                        axis: d.axis,
                        dir: d.dir,
                        factor,
                    }
                }
            }
        })
    }

    /// Camera controls: right-drag looks around (and WASD/QE fly, the wheel sets the speed),
    /// middle-drag or the hand tool pans, Alt+left-drag orbits, the wheel zooms. In 2D mode
    /// every drag pans.
    fn navigate(&mut self, ui: &Ui, resp: &egui::Response, rect: Rect, tool: Tool) {
        let two_d = self.camera.two_d;
        let cam = &mut self.camera;
        let delta = resp.drag_delta();
        let alt = ui.input(|i| i.modifiers.alt);
        let pan_scale = cam.half_height() * 2.0 / rect.height().max(1.0);
        let pan = |cam: &mut EditorCamera, d: Vec2| {
            let r = cam.rotation();
            cam.pivot += (r * Vec3::NEG_X * d.x + r * Vec3::Y * d.y) * pan_scale;
        };
        let flying = resp.dragged_by(PointerButton::Secondary);
        if flying && !two_d {
            self.follow = false;
            let eye = cam.position();
            let look = 0.005 * self.look_sensitivity;
            cam.yaw -= delta.x * look;
            cam.pitch = (cam.pitch - delta.y * look).clamp(-1.55, 1.55);
            cam.pivot = eye + cam.forward() * cam.distance;
            // Fly.
            let (dt, keys, fast) = ui.input(|i| {
                let k = |key| if i.key_down(key) { 1.0 } else { 0.0 };
                (
                    i.stable_dt.min(0.1),
                    Vec3::new(
                        k(Key::D) - k(Key::A),
                        k(Key::E) - k(Key::Q),
                        k(Key::S) - k(Key::W),
                    ),
                    i.modifiers.shift,
                )
            });
            if keys != Vec3::ZERO {
                let speed = cam.distance.max(2.0)
                    * self.options.camera_speed
                    * if fast { 3.0 } else { 1.0 };
                cam.pivot += cam.rotation() * keys * speed * dt;
                ui.ctx().request_repaint();
            }
        } else if resp.dragged_by(PointerButton::Middle)
            || (resp.dragged_by(PointerButton::Primary) && tool == Tool::Hand && !alt)
            || (two_d && (flying || (resp.dragged_by(PointerButton::Primary) && alt)))
        {
            self.follow = false;
            pan(cam, delta);
        } else if resp.dragged_by(PointerButton::Primary) && alt {
            let look = 0.006 * self.look_sensitivity;
            cam.yaw -= delta.x * look;
            cam.pitch = (cam.pitch - delta.y * look).clamp(-1.55, 1.55);
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                if flying {
                    // While flying the wheel sets the speed.
                    let s = &mut self.options.camera_speed;
                    *s = (*s * (1.0 + scroll * 0.002)).clamp(0.01, 100.0);
                    self.speed_shown = Some(ui.input(|i| i.time));
                } else {
                    let zoom = 0.0015 * self.zoom_speed;
                    let cam = &mut self.camera;
                    cam.distance = (cam.distance * (1.0 - scroll * zoom)).clamp(0.05, 20_000.0);
                }
            }
        }
    }

    /// Messages over the view: the flying speed while it changes, the camera following.
    fn overlay(&self, ui: &Ui, rect: Rect, t: &Tokens) {
        let now = ui.input(|i| i.time);
        let mut lines = Vec::new();
        if self.speed_shown.is_some_and(|at| now - at < 1.2) {
            lines.push(format!("Camera speed {:.2}", self.options.camera_speed));
            ui.ctx().request_repaint();
        }
        if self.follow {
            lines.push("Following the selection (pan to stop)".to_owned());
        }
        for (i, text) in lines.iter().enumerate() {
            let p = pos2(rect.left() + 12.0, rect.bottom() - 14.0 - i as f32 * 20.0);
            let galley =
                ui.painter()
                    .layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), t.text);
            let bg = Rect::from_min_size(
                p - vec2(6.0, galley.size().y / 2.0 + 3.0),
                galley.size() + vec2(12.0, 6.0),
            );
            ui.painter()
                .rect_filled(bg, t.radius, t.card.gamma_multiply(0.9));
            ui.painter()
                .galley(p - vec2(0.0, galley.size().y / 2.0), galley, t.text);
        }
    }

    /// The axes in the top-right corner: clicking one looks along it, clicking the middle or
    /// the label switches between perspective and isometric.
    fn orientation_gizmo(&mut self, ui: &Ui, rect: Rect, view: &Proj, t: &Tokens) {
        let center = pos2(rect.right() - 52.0, rect.top() + 56.0);
        let inv = view.rotation.inverse();
        let mut ends: Vec<(f32, Vec3, usize, bool)> = Vec::new();
        for (i, axis) in AXES.iter().enumerate() {
            for positive in [true, false] {
                let a = if positive { *axis } else { -*axis };
                let v = inv * a;
                ends.push((v.z, a, i, positive));
            }
        }
        // The ones pointing away first.
        ends.sort_by(|a, b| a.0.total_cmp(&b.0));
        let painter = ui.painter();
        painter.circle_filled(center, 40.0, Color32::from_black_alpha(40));
        let pointer = ui.ctx().pointer_hover_pos();
        let clicked = ui.input(|i| i.pointer.primary_clicked());
        let mut on_axis = false;
        for (_, a, i, positive) in ends {
            let v = inv * a;
            let p = center + vec2(v.x, -v.y) * 30.0;
            let color = AXIS_COLORS[i];
            let hovered = pointer.is_some_and(|q| q.distance(p) < 9.0);
            on_axis |= hovered;
            if positive {
                painter.line_segment([center, p], Stroke::new(2.0, color));
                painter.circle_filled(p, 8.0, if hovered { HOVERED_AXIS } else { color });
                painter.text(
                    p,
                    egui::Align2::CENTER_CENTER,
                    ["X", "Y", "Z"][i],
                    crate::theme::semibold(10.0),
                    Color32::from_gray(20),
                );
            } else {
                painter.circle_filled(
                    p,
                    6.0,
                    if hovered {
                        HOVERED_AXIS
                    } else {
                        Color32::from_gray(150).gamma_multiply(0.8)
                    },
                );
            }
            if hovered && clicked {
                // Look from that side towards the pivot.
                self.camera.look_along(-a);
            }
        }
        // The middle: perspective or isometric.
        let mid_hovered = !on_axis && pointer.is_some_and(|q| q.distance(center) < 7.0);
        painter.rect_filled(
            Rect::from_center_size(center, vec2(10.0, 10.0)),
            1.5,
            if mid_hovered {
                HOVERED_AXIS
            } else {
                Color32::from_gray(200)
            },
        );
        let label_pos = pos2(center.x, center.y + 50.0);
        let label_hovered = pointer.is_some_and(|q| (q - label_pos).abs().max_elem() < 14.0);
        painter.text(
            label_pos,
            egui::Align2::CENTER_CENTER,
            if self.camera.orthographic {
                "Iso"
            } else {
                "Persp"
            },
            egui::FontId::proportional(11.0),
            if label_hovered {
                t.accent
            } else if t.dark() {
                Color32::from_gray(210)
            } else {
                Color32::from_gray(40)
            },
        );
        if clicked && (mid_hovered || label_hovered) {
            self.camera.orthographic = !self.camera.orthographic;
        }
    }
}

fn paint_frustum(ui: &Ui, view: &Proj, m: Mat4, cam: &Camera, color: Color32) {
    let half_h = match cam.projection {
        Projection::Perspective => (cam.field_of_view.to_radians() * 0.5).tan(),
        Projection::Orthographic => 0.0,
    };
    let depth = 1.2;
    let half_h = half_h * depth;
    let half_w = half_h * 16.0 / 9.0;
    let corners = [
        Vec3::new(-half_w, -half_h, -depth),
        Vec3::new(half_w, -half_h, -depth),
        Vec3::new(half_w, half_h, -depth),
        Vec3::new(-half_w, half_h, -depth),
    ]
    .map(|c| m.transform_point3(c));
    let origin = m.transform_point3(Vec3::ZERO);
    let stroke = Stroke::new(1.0, color.gamma_multiply(0.8));
    for i in 0..4 {
        for (a, b) in [(origin, corners[i]), (corners[i], corners[(i + 1) % 4])] {
            if let Some((a, b)) = view.segment(a, b) {
                ui.painter().line_segment([a, b], stroke);
            }
        }
    }
}

/// An Optimized collider's edges around these meshes (placed in its space), worked out once
/// for the same meshes where they are and the same settings, and kept.
fn optimized_edges(
    meshes: &[(std::sync::Arc<MeshData>, Mat4)],
    parts: u32,
    faces: u32,
) -> std::sync::Arc<Vec<[Vec3; 2]>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    type Edges = Arc<Vec<[Vec3; 2]>>;
    static CACHE: OnceLock<Mutex<HashMap<Vec<i64>, Edges>>> = OnceLock::new();
    // The meshes, where they are (to the millimetre), and the settings.
    let mut key = vec![i64::from(parts), i64::from(faces)];
    for (m, at) in meshes {
        key.push(Arc::as_ptr(m) as i64);
        key.extend(
            at.to_cols_array()
                .iter()
                .map(|v| (v * 1000.0).round() as i64),
        );
    }
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(e) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return e;
    }
    let edges = Arc::new(umbara_physics::optimized_collider_edges(
        meshes, parts, faces, 20_000,
    ));
    if let Ok(mut c) = cache.lock() {
        if c.len() > 64 {
            c.clear();
        }
        c.insert(key, edges.clone());
    }
    edges
}

/// A mesh collider's edges, worked out once per mesh and shape (a convex decomposition takes
/// a while) and kept.
fn mesh_edges(
    shape: umbara_scene::components::ColliderShape,
    mesh: &MeshData,
) -> std::sync::Arc<Vec<[Vec3; 2]>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    type Key = (usize, umbara_scene::components::ColliderShape);
    type Edges = Arc<Vec<[Vec3; 2]>>;
    static CACHE: OnceLock<Mutex<HashMap<Key, Edges>>> = OnceLock::new();
    let key = (std::ptr::from_ref(mesh) as usize, shape);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(e) = cache.lock().ok().and_then(|c| c.get(&key).cloned()) {
        return e;
    }
    let edges = Arc::new(umbara_physics::mesh_collider_edges(shape, mesh, 20_000));
    if let Ok(mut c) = cache.lock() {
        if c.len() > 256 {
            c.clear();
        }
        c.insert(key, edges.clone());
    }
    edges
}

/// The colour of post-processing volumes (as their profiles' in the Project panel).
const VOLUME: Color32 = Color32::from_rgb(220, 160, 210);

/// The colour of reverb zones (as sounds' in the Hierarchy).
const REVERB: Color32 = Color32::from_rgb(110, 200, 190);

/// A local volume's shape: its box, or its sphere's three rings.
fn paint_volume(ui: &Ui, view: &Proj, m: Mat4, v: &umbara_scene::components::Volume, s: Stroke) {
    paint_shape(ui, view, m, v.shape, v.size, v.radius, 0.0, s);
}

/// A box of `size` or a sphere of `radius` on an entity at `m` (a volume's, a reverb zone's),
/// grown by `grow` meters all round: the box's edges, or the sphere's three rings.
#[allow(clippy::too_many_arguments)]
fn paint_shape(
    ui: &Ui,
    view: &Proj,
    m: Mat4,
    shape: umbara_scene::components::VolumeShape,
    size: Vec3,
    radius: f32,
    grow: f32,
    s: Stroke,
) {
    match shape {
        umbara_scene::components::VolumeShape::Box => {
            let (scale, rot, center) = m.to_scale_rotation_translation();
            // Grown in meters, whatever the entity's scale.
            let half = size.abs() * 0.5 * scale.abs() + Vec3::splat(grow.max(0.0));
            let placed = Mat4::from_rotation_translation(rot, center);
            paint_box(ui, view, placed, Vec3::ZERO, half, s);
        }
        umbara_scene::components::VolumeShape::Sphere => {
            let (scale, _, center) = m.to_scale_rotation_translation();
            let r = radius.abs() * scale.abs().max_element() + grow.max(0.0);
            for (a, b) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
                polyline(ui, view, Mat4::IDENTITY, &ring(center, a, b, r, 48), s);
            }
        }
    }
}

/// A selected light's reach: a point light's sphere, a spot light's cone.
fn paint_light_range(ui: &Ui, view: &Proj, m: Mat4, light: &Light) {
    let s = Stroke::new(1.0, Color32::from_rgb(250, 214, 100).gamma_multiply(0.7));
    let pos = m.transform_point3(Vec3::ZERO);
    match light.kind {
        LightKind::Point => {
            for (u, v) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
                polyline(
                    ui,
                    view,
                    Mat4::IDENTITY,
                    &ring(pos, u, v, light.range, 48),
                    s,
                );
            }
        }
        LightKind::Spot => {
            let (_, rot, _) = m.to_scale_rotation_translation();
            let dir = rot * Vec3::NEG_Z;
            let (u, v) = (rot * Vec3::X, rot * Vec3::Y);
            let half = (light.spot_angle.clamp(1.0, 179.0) * 0.5).to_radians();
            let end = pos + dir * light.range * half.cos();
            let r = light.range * half.sin();
            polyline(ui, view, Mat4::IDENTITY, &ring(end, u, v, r, 40), s);
            for d in [u, -u, v, -v] {
                polyline(ui, view, Mat4::IDENTITY, &[pos, end + d * r], s);
            }
        }
        LightKind::Area => {
            // Its rectangle, and where it shines.
            let (_, rot, _) = m.to_scale_rotation_translation();
            let (r, u, f) = (rot * Vec3::X, rot * Vec3::Y, rot * Vec3::NEG_Z);
            let (w, h) = (light.area_size.x * 0.5, light.area_size.y * 0.5);
            let c = |x: f32, y: f32| pos + r * x * w + u * y * h;
            polyline(
                ui,
                view,
                Mat4::IDENTITY,
                &[
                    c(-1.0, -1.0),
                    c(1.0, -1.0),
                    c(1.0, 1.0),
                    c(-1.0, 1.0),
                    c(-1.0, -1.0),
                ],
                s,
            );
            polyline(
                ui,
                view,
                Mat4::IDENTITY,
                &[pos, pos + f * w.max(h).max(0.5)],
                s,
            );
        }
        LightKind::Disc => {
            // Its ellipse, and where it shines.
            let (_, rot, _) = m.to_scale_rotation_translation();
            let (r, u, f) = (rot * Vec3::X, rot * Vec3::Y, rot * Vec3::NEG_Z);
            let (w, h) = (light.area_size.x * 0.5, light.area_size.y * 0.5);
            let rim: Vec<Vec3> = (0..=48)
                .map(|i| {
                    let a = i as f32 / 48.0 * std::f32::consts::TAU;
                    pos + r * a.cos() * w + u * a.sin() * h
                })
                .collect();
            polyline(ui, view, Mat4::IDENTITY, &rim, s);
            polyline(
                ui,
                view,
                Mat4::IDENTITY,
                &[pos, pos + f * w.max(h).max(0.5)],
                s,
            );
        }
        LightKind::Tube => {
            // Its axis, a ring round each end and its reach round the middle.
            let (_, rot, _) = m.to_scale_rotation_translation();
            let (r, u, f) = (rot * Vec3::X, rot * Vec3::Y, rot * Vec3::NEG_Z);
            let half = light.area_size.x * 0.5;
            let thick = (light.area_size.y * 0.5).max(0.02);
            polyline(
                ui,
                view,
                Mat4::IDENTITY,
                &[pos - r * half, pos + r * half],
                s,
            );
            for end in [pos - r * half, pos + r * half] {
                polyline(ui, view, Mat4::IDENTITY, &ring(end, u, f, thick, 16), s);
            }
            polyline(
                ui,
                view,
                Mat4::IDENTITY,
                &ring(pos, u, f, light.range, 48),
                s,
            );
        }
        LightKind::Pyramid | LightKind::Box => {
            // Its beam: a pyramid out to its range, or a box as deep.
            let (_, rot, _) = m.to_scale_rotation_translation();
            let (r, u, f) = (rot * Vec3::X, rot * Vec3::Y, rot * Vec3::NEG_Z);
            let end = pos + f * light.range;
            let (w, h) = if light.kind == LightKind::Box {
                (light.area_size.x * 0.5, light.area_size.y * 0.5)
            } else {
                let up = (light.spot_angle.clamp(1.0, 179.0) * 0.5)
                    .to_radians()
                    .tan();
                let aspect = if light.area_size.y > 0.0 {
                    light.area_size.x / light.area_size.y
                } else {
                    1.0
                };
                (up * aspect * light.range, up * light.range)
            };
            let rect = |c: Vec3, w: f32, h: f32| {
                [
                    c - r * w - u * h,
                    c + r * w - u * h,
                    c + r * w + u * h,
                    c - r * w + u * h,
                    c - r * w - u * h,
                ]
            };
            let far = rect(end, w, h);
            polyline(ui, view, Mat4::IDENTITY, &far, s);
            let near = if light.kind == LightKind::Box {
                let near = rect(pos, w, h);
                polyline(ui, view, Mat4::IDENTITY, &near, s);
                near
            } else {
                [pos; 5]
            };
            for i in 0..4 {
                polyline(ui, view, Mat4::IDENTITY, &[near[i], far[i]], s);
            }
        }
        LightKind::Directional => {}
    }
}

/// The colour colliders are drawn in.
const COLLIDER: Color32 = Color32::from_rgb(120, 230, 120);

/// A circle of `n` points around `c` in the plane of `u` and `v`.
fn ring(c: Vec3, u: Vec3, v: Vec3, r: f32, n: usize) -> Vec<Vec3> {
    (0..=n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            c + (u * a.cos() + v * a.sin()) * r
        })
        .collect()
}

/// A polyline in the entity's space (`m`), on screen.
fn polyline(ui: &Ui, view: &Proj, m: Mat4, points: &[Vec3], stroke: Stroke) {
    for w in points.windows(2) {
        if let Some((a, b)) = view.segment(m.transform_point3(w[0]), m.transform_point3(w[1])) {
            ui.painter().line_segment([a, b], stroke);
        }
    }
}

/// A capsule along Y in the entity's space: `half` the straight part's half height.
fn paint_capsule(ui: &Ui, view: &Proj, m: Mat4, c: Vec3, r: f32, half: f32, color: Color32) {
    let s = Stroke::new(1.2, color);
    let (top, bottom) = (c + Vec3::Y * half, c - Vec3::Y * half);
    polyline(ui, view, m, &ring(top, Vec3::X, Vec3::Z, r, 32), s);
    polyline(ui, view, m, &ring(bottom, Vec3::X, Vec3::Z, r, 32), s);
    for d in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
        polyline(ui, view, m, &[top + d * r, bottom + d * r], s);
    }
    // The end caps: half circles in the XY and ZY planes.
    for side in [Vec3::X, Vec3::Z] {
        let cap = |center: Vec3, up: Vec3| -> Vec<Vec3> {
            (0..=16)
                .map(|i| {
                    let a = i as f32 / 16.0 * std::f32::consts::PI;
                    center + (side * a.cos() + up * a.sin()) * r
                })
                .collect()
        };
        polyline(ui, view, m, &cap(top, Vec3::Y), s);
        polyline(ui, view, m, &cap(bottom, Vec3::NEG_Y), s);
    }
}

/// A collider's shape in wireframe, as physics will see it (sized to the mesh when it fits).
fn paint_collider(
    ui: &Ui,
    view: &Proj,
    m: Mat4,
    c: &umbara_scene::components::Collider,
    mesh: Option<&MeshData>,
    color: Color32,
) {
    use umbara_scene::components::ColliderShape;
    let s = Stroke::new(1.2, color);
    let bounds = mesh.map(|m| (m.max - m.min, (m.max + m.min) * 0.5));
    let fit = c.fit_to_mesh && bounds.is_some();
    let (size, offset) = match (fit, bounds) {
        (true, Some(b)) => b,
        _ => (c.size, Vec3::ZERO),
    };
    let center = c.center + offset;
    let shape = match c.shape {
        ColliderShape::ConvexHull | ColliderShape::ConvexDecomposition | ColliderShape::Mesh => {
            match mesh {
                Some(mesh) => {
                    // Its real shape: the triangles, the hull or the convex parts.
                    let m = m * Mat4::from_translation(c.center);
                    for [a, b] in mesh_edges(c.shape, mesh).iter() {
                        if let Some((a, b)) =
                            view.segment(m.transform_point3(*a), m.transform_point3(*b))
                        {
                            ui.painter().line_segment([a, b], s);
                        }
                    }
                    return;
                }
                None => ColliderShape::Box,
            }
        }
        other => other,
    };
    match shape {
        ColliderShape::Box => paint_box(ui, view, m, center, size * 0.5, s),
        ColliderShape::Sphere => {
            let r = if fit {
                size.max_element() * 0.5
            } else {
                c.radius
            };
            for (u, v) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
                polyline(ui, view, m, &ring(center, u, v, r, 40), s);
            }
        }
        ColliderShape::Capsule | ColliderShape::Cylinder => {
            let (r, h) = if fit {
                (size.x.max(size.z) * 0.5, size.y)
            } else {
                (c.radius, c.height)
            };
            if shape == ColliderShape::Capsule {
                paint_capsule(ui, view, m, center, r, (h * 0.5 - r).max(0.0), color);
            } else {
                let (top, bottom) = (center + Vec3::Y * h * 0.5, center - Vec3::Y * h * 0.5);
                polyline(ui, view, m, &ring(top, Vec3::X, Vec3::Z, r, 32), s);
                polyline(ui, view, m, &ring(bottom, Vec3::X, Vec3::Z, r, 32), s);
                for d in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
                    polyline(ui, view, m, &[top + d * r, bottom + d * r], s);
                }
            }
        }
        _ => {}
    }
}

fn paint_box(ui: &Ui, view: &Proj, m: Mat4, c: Vec3, h: Vec3, s: Stroke) {
    let corner = |i: usize| {
        c + Vec3::new(
            if i & 1 == 0 { -h.x } else { h.x },
            if i & 2 == 0 { -h.y } else { h.y },
            if i & 4 == 0 { -h.z } else { h.z },
        )
    };
    for i in 0..8 {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                polyline(ui, view, m, &[corner(i), corner(i | bit)], s);
            }
        }
    }
}

/// A navmesh over the ground: its polygons filled faintly (higher ones lighter), the edges
/// against walls bright, those between polygons faint; a little above the ground so it
/// isn't hidden in it.
fn paint_navmesh(ui: &Ui, view: &Proj, mesh: &umbara_nav::NavMesh) {
    let up = Vec3::Y * 0.04;
    let fill = Color32::from_rgba_unmultiplied(60, 170, 235, 70);
    let wall = Stroke::new(1.4, Color32::from_rgb(90, 200, 255));
    let inner = Stroke::new(0.6, Color32::from_rgba_unmultiplied(90, 200, 255, 70));
    let painter = ui.painter();
    for k in 0..mesh.tile_count() {
        let Some(t) = mesh.tile(k) else {
            continue;
        };
        for p in &t.polys {
            let pts: Vec<Vec3> = p.verts.iter().map(|&v| t.verts[v as usize] + up).collect();
            let screen: Option<Vec<Pos2>> = pts.iter().map(|&q| view.project(q)).collect();
            if let Some(screen) = screen {
                painter.add(egui::Shape::convex_polygon(screen, fill, Stroke::NONE));
            }
            let n = pts.len();
            for (i, e) in p.edges.iter().enumerate() {
                let stroke = if matches!(e, umbara_nav::PolyEdge::Wall) {
                    wall
                } else {
                    inner
                };
                if let Some((a, b)) = view.segment(pts[i], pts[(i + 1) % n]) {
                    painter.line_segment([a, b], stroke);
                }
            }
        }
    }
    for l in mesh.offmesh_links() {
        paint_nav_link(
            ui,
            view,
            l.start,
            l.end,
            l.bidirectional,
            Stroke::new(2.0, Color32::from_rgb(250, 220, 60)),
        );
    }
}

/// A Nav Link: an arc from its start to its end, an arrowhead at the end (and the start,
/// both ways).
fn paint_nav_link(ui: &Ui, view: &Proj, a: Vec3, b: Vec3, both: bool, s: Stroke) {
    let len = a.distance(b);
    let h = (len * 0.25).clamp(0.2, 1.5);
    let pts: Vec<Vec3> = (0..=16)
        .map(|i| {
            let t = i as f32 / 16.0;
            a.lerp(b, t) + Vec3::Y * h * 4.0 * t * (1.0 - t)
        })
        .collect();
    polyline(ui, view, Mat4::IDENTITY, &pts, s);
    for (end, before) in [(b, pts[15])]
        .into_iter()
        .chain(both.then_some((a, pts[1])))
    {
        if let (Some(e), Some(p)) = (view.project(end), view.project(before)) {
            let d = (p - e).normalized() * 9.0;
            let side = egui::vec2(-d.y, d.x) * 0.5;
            ui.painter().line_segment([e, e + d + side], s);
            ui.painter().line_segment([e, e + d - side], s);
        }
    }
}

/// The pickable entity whose mesh is nearest at pixel `at` of a view `size` pixels big, by
/// the renderer's ID buffer: what is seen there, cutouts and all, however many triangles.
/// Meshes that can't be picked are left out, so they don't hide what is behind them.
fn pick_by_id(
    renderer: &mut Renderer,
    view: &umbara_render::View,
    items: &[umbara_render::DrawItem],
    size: [u32; 2],
    at: [u32; 2],
    scene: &Scene,
    vis: &Visibility,
) -> Option<Entity> {
    let ids: std::collections::HashMap<u32, Entity> = pickable(scene, vis)
        .into_iter()
        .map(|e| (frame::entity_id(e), e))
        .collect();
    let items: Vec<umbara_render::DrawItem> = items
        .iter()
        .filter(|it| ids.contains_key(&it.id))
        .cloned()
        .collect();
    let id = renderer.pick(view, &items, size, at)?;
    ids.get(&id).copied()
}

/// What can be clicked: active, shown and pickable.
fn pickable(scene: &Scene, vis: &Visibility) -> Vec<Entity> {
    scene
        .walk()
        .into_iter()
        .filter(|&e| scene.active_in_hierarchy(e) && vis.is_pickable(scene, e))
        .collect()
}

/// The entity under a point of the view: camera and light icons first, then the nearest mesh,
/// by the GPU's ID buffer when the view was drawn (by rays against the meshes otherwise).
/// Where a ray first meets a visible mesh of the scene, and that face's normal (world).
fn surface_hit(
    scene: &Scene,
    vis: &Visibility,
    assets: &mut Assets,
    origin: Vec3,
    dir: Vec3,
) -> Option<(Vec3, Vec3)> {
    pickable(scene, vis)
        .into_iter()
        .filter_map(|e| {
            let mr = scene.get::<MeshRenderer>(e)?;
            if !mr.enabled {
                return None;
            }
            let mesh = assets.mesh(scene, e)?;
            let world = scene.global_matrix(e);
            let inv = world.inverse();
            let (t, n) =
                mesh.ray_hit_normal(inv.transform_point3(origin), inv.transform_vector3(dir))?;
            let normal = inv.transpose().transform_vector3(n).normalize_or(Vec3::Y);
            Some((t, origin + dir * t, normal))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, at, n)| (at, n))
}

#[allow(clippy::too_many_arguments)]
fn pick(
    scene: &Scene,
    view: &Proj,
    p: Pos2,
    vis: &Visibility,
    assets: &mut Assets,
    gpu: Option<&mut Gpu>,
    rect: Rect,
    ppp: f32,
) -> Option<Entity> {
    let all = pickable(scene, vis);
    let icon_hit = all.iter().copied().find(|&e| {
        (scene.has::<Camera>(e) || scene.has::<Light>(e))
            && view
                .project(scene.global_matrix(e).transform_point3(Vec3::ZERO))
                .is_some_and(|q| q.distance(p) < 13.0)
    });
    if icon_hit.is_some() {
        return icon_hit;
    }
    if let Some(gpu) = gpu {
        let at = (p - rect.min) * ppp;
        if at.x >= 0.0
            && at.y >= 0.0
            && let Some(hit) = gpu.pick_scene(scene, vis, [at.x as u32, at.y as u32])
        {
            return hit;
        }
    }
    let (origin, dir) = view.ray(p);
    all.into_iter()
        .filter_map(|e| {
            let mr = scene.get::<MeshRenderer>(e)?;
            if !mr.enabled {
                return None;
            }
            let mesh = assets.mesh(scene, e)?;
            let inv = scene.global_matrix(e).inverse();
            let o = inv.transform_point3(origin);
            let d = inv.transform_vector3(dir);
            mesh.ray_hit(o, d).map(|t| (e, t))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(e, _)| e)
}

/// The entities a selection rectangle touches: meshes whose bounds on screen overlap it,
/// cameras and lights whose icon is inside.
fn in_rect(
    scene: &Scene,
    view: &Proj,
    r: Rect,
    vis: &Visibility,
    assets: &mut Assets,
) -> Vec<Entity> {
    pickable(scene, vis)
        .into_iter()
        .filter(|&e| {
            let m = scene.global_matrix(e);
            if scene.has::<Camera>(e) || scene.has::<Light>(e) {
                return view
                    .project(m.transform_point3(Vec3::ZERO))
                    .is_some_and(|p| r.contains(p));
            }
            let Some(mesh) = assets.mesh(scene, e) else {
                return false;
            };
            let corners: Vec<Pos2> = (0..8)
                .filter_map(|i| {
                    let c = Vec3::new(
                        if i & 1 == 0 { mesh.min.x } else { mesh.max.x },
                        if i & 2 == 0 { mesh.min.y } else { mesh.max.y },
                        if i & 4 == 0 { mesh.min.z } else { mesh.max.z },
                    );
                    view.project(m.transform_point3(c))
                })
                .collect();
            !corners.is_empty() && Rect::from_points(&corners).intersects(r)
        })
        .collect()
}

/// The vertex of `entities`' meshes nearest to `p` on screen, within `max` points.
fn nearest_vertex(
    scene: &Scene,
    entities: &[Entity],
    view: &Proj,
    p: Pos2,
    assets: &mut Assets,
    max: f32,
) -> Option<(Vec3, f32)> {
    let mut best: Option<(Vec3, f32)> = None;
    for &e in entities {
        let m = scene.global_matrix(e);
        let mut consider = |w: Vec3| {
            if let Some(s) = view.project(w) {
                let d = s.distance(p);
                if d <= max && best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((w, d));
                }
            }
        };
        consider(m.transform_point3(Vec3::ZERO));
        if let Some(mesh) = assets.mesh(scene, e) {
            let step = (mesh.positions.len() / 20_000).max(1);
            for v in mesh.positions.iter().step_by(step) {
                consider(m.transform_point3(Vec3::from(*v)));
            }
        }
    }
    best
}

/// The Game view: the scene through its first camera, drawn as the player draws it.
/// The Game view's size: the panel's, an aspect ratio or a fixed resolution (scaled to fit),
/// with bars around what doesn't fill the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameAspect {
    #[default]
    Free,
    Ratio(u32, u32),
    Resolution(u32, u32),
}

impl GameAspect {
    /// What the Game view's bar offers.
    pub const PRESETS: [GameAspect; 11] = [
        GameAspect::Free,
        GameAspect::Ratio(16, 9),
        GameAspect::Ratio(16, 10),
        GameAspect::Ratio(4, 3),
        GameAspect::Ratio(21, 9),
        GameAspect::Ratio(9, 16),
        GameAspect::Resolution(1280, 720),
        GameAspect::Resolution(1920, 1080),
        GameAspect::Resolution(2560, 1440),
        GameAspect::Resolution(3840, 2160),
        GameAspect::Resolution(1080, 1920),
    ];

    pub fn label(self) -> String {
        match self {
            GameAspect::Free => "Free Aspect".to_owned(),
            GameAspect::Ratio(w, h) => format!("{w}:{h} Aspect"),
            GameAspect::Resolution(w, h) => format!("{w}×{h}"),
        }
    }

    /// Width over height, if fixed.
    fn ratio(self) -> Option<f32> {
        match self {
            GameAspect::Free => None,
            GameAspect::Ratio(w, h) | GameAspect::Resolution(w, h) => {
                Some(w as f32 / h.max(1) as f32)
            }
        }
    }

    /// Where the game shows inside `area`: all of it, or the biggest centred rectangle of
    /// the right shape.
    pub fn fit(self, area: Rect) -> Rect {
        let Some(r) = self.ratio() else {
            return area;
        };
        let size = if area.width() / area.height().max(1.0) > r {
            vec2(area.height() * r, area.height())
        } else {
            vec2(area.width(), area.width() / r)
        };
        egui::emath::GuiRounding::round_ui(Rect::from_center_size(area.center(), size))
    }

    /// The pixels the game is drawn at: a fixed resolution's, or the screen's.
    pub fn pixels(self, shown: [u32; 2]) -> [u32; 2] {
        match self {
            GameAspect::Resolution(w, h) => [w, h],
            _ => shown,
        }
    }
}

/// What the Stats overlay shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GameStats {
    /// Frames a second while playing (an average): none when not, as the editor then only
    /// draws when something changes.
    pub fps: Option<f32>,
    /// The game frame's cost: preparing and sending it (CPU) and drawing it (GPU, when the
    /// GPU can tell).
    pub cpu_ms: f32,
    pub gpu_ms: Option<f32>,
    pub entities: usize,
    /// What's drawn: the objects in the cameras' views and their triangles (not what's
    /// outside them, which the renderer leaves out), and those drawn only for their shadows.
    pub draw_calls: usize,
    pub triangles: usize,
    pub shadow_draws: usize,
    /// Objects baked occlusion culling left out of the cameras' views.
    pub occlusion_culled: usize,
    /// What the renderer asked the GPU to draw (its draws and state changes, the objects
    /// GPU occlusion culling left out), when the game was drawn.
    pub draws: Option<umbara_render::DrawStats>,
    pub resolution: [u32; 2],
    /// What it's drawn at before being brought up to `resolution` (a render scale below 1).
    pub rendered: [u32; 2],
    /// While playing.
    pub physics: Option<umbara_physics::PhysicsStats>,
    /// Frame generation's frames shown for each drawn, while playing (1: off).
    pub frame_generation: u32,
}

impl GameStats {
    pub fn lines(&self) -> Vec<String> {
        let gpu = self
            .gpu_ms
            .map_or_else(|| "n/a".to_owned(), |g| format!("{g:.2} ms"));
        let mut lines = vec![
            match self.fps {
                Some(fps) => format!("{fps:.0} FPS ({:.1} ms)", 1000.0 / fps.max(0.001)),
                None => "FPS: while playing".to_owned(),
            },
            format!("CPU: {:.2} ms  GPU: {gpu}", self.cpu_ms),
        ];
        if self.frame_generation > 1 {
            let m = self.frame_generation;
            lines.push(match self.fps {
                Some(fps) => format!("Frame Generation: {m}x ({:.0} drawn)", fps / m as f32),
                None => format!("Frame Generation: {m}x"),
            });
        }
        lines.extend([
            if self.rendered == self.resolution || self.rendered == [0, 0] {
                format!("Resolution: {}×{}", self.resolution[0], self.resolution[1])
            } else {
                format!(
                    "Resolution: {}×{} (from {}×{})",
                    self.resolution[0], self.resolution[1], self.rendered[0], self.rendered[1]
                )
            },
            format!("Entities: {}", self.entities),
            if self.shadow_draws > 0 {
                format!(
                    "Objects: {} (+{} shadows only)",
                    self.draw_calls, self.shadow_draws
                )
            } else {
                format!("Objects: {}", self.draw_calls)
            },
            format!("Triangles: {}", group_thousands(self.triangles)),
        ]);
        if let Some(d) = &self.draws {
            lines.push(format!(
                "Draws: {} (+{} shadows)",
                d.main.draws, d.shadows.draws
            ));
            lines.push(format!(
                "Calls: {}  Pipelines: {}",
                d.main.calls + d.shadows.calls,
                d.main.pipelines + d.shadows.pipelines
            ));
        }
        let gpu_culled = self.draws.map_or(0, |d| d.occluded as usize);
        if self.occlusion_culled > 0 || gpu_culled > 0 {
            lines.push(format!(
                "Occlusion culled: {}",
                self.occlusion_culled + gpu_culled
            ));
        }
        if let Some(p) = &self.physics {
            lines.push(format!("Bodies: {}  Colliders: {}", p.bodies, p.colliders));
            lines.push(format!("Contacts: {}  Joints: {}", p.contacts, p.joints));
            lines.push(format!(
                "Physics step: {:.2} ms",
                p.step_time.as_secs_f32() * 1000.0
            ));
        }
        lines
    }
}

fn group_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The Scene view's camera as the renderer takes it: the scene's sky, lights and probes, the
/// project's quality (at full resolution, without temporal effects that would trail as the
/// view moves), the ground grid.
/// A debug view shows what it shows as it is: no post-processing over it (ambient occlusion
/// kept for its own view).
fn debug_look(view: &mut umbara_render::View, debug: umbara_render::DebugView) {
    use umbara_render::DebugView;
    view.debug = debug;
    // Lit, and the path traced view: as the game's camera would show them.
    if matches!(debug, DebugView::Lit | DebugView::PathTraced) {
        return;
    }
    view.post = umbara_render::Post {
        tonemapper: umbara_render::Tonemapper::None,
        ao_intensity: view.post.ao_intensity,
        ao_radius: view.post.ao_radius,
        ao_denoise: view.post.ao_denoise,
        ao_half: view.post.ao_half,
        ..Default::default()
    };
    view.effects.clear();
    let q = &mut view.quality;
    q.bloom = false;
    q.ssr = false;
    if debug != DebugView::AmbientOcclusion {
        q.ambient_occlusion = umbara_render::AmbientOcclusion::Off;
    }
}

#[allow(clippy::too_many_arguments)]
fn scene_camera_draw(
    scene: &Scene,
    assets: &mut Assets,
    state: &mut FrameState,
    camera: &EditorCamera,
    proj: &Proj,
    vis: &Visibility,
    dt: f32,
    ghost: Option<&Scene>,
    smaa: bool,
) -> CameraDraw {
    let mut view = proj.render_view();
    let graphics = assets.graphics;
    view.environment = frame::environment(
        &scene.settings.lighting,
        frame::sun(scene),
        assets.db,
        assets.cache,
    );
    (view.lights, view.cookies) =
        frame::lights_with_cookies(scene, graphics.shadow_filtering, assets.db, assets.cache);
    view.wind = frame::wind(scene, view.time);
    if graphics.reflection_probes {
        view.probes = frame::probes(scene, assets.db, assets.cache, state);
    }
    let mut quality = frame::quality(graphics);
    quality.render_scale = 1.0;
    quality.upscaler = umbara_render::Upscaler::Bilinear;
    // The game's look where the view is: the volumes reaching it over the default profile.
    (view.post, view.effects) = frame::camera_look(
        scene,
        camera.position(),
        u32::MAX,
        true,
        None,
        graphics,
        assets.db,
        assets.cache,
        state,
        &mut quality,
    );
    // The editor's own (Preferences), not a camera's: SMAA or none (TAA, which builds on
    // earlier frames, would trail as the view jumps about).
    quality.anti_aliasing = if smaa {
        umbara_render::AntiAliasing::Smaa
    } else {
        umbara_render::AntiAliasing::None
    };
    view.quality = quality;
    view.grid = Some(0.35);
    view.dt = dt;
    let ortho = camera.ortho().then(|| camera.half_height());
    // The hierarchy walked once for all the view gathers (Surface Attachments carried).
    let pass = frame::world_pass(scene, assets.db, assets.cache, state);
    let mut items = frame::free_view_items(
        scene,
        &pass,
        assets.db,
        assets.cache,
        state,
        &|e| vis.is_hidden(scene, e),
        camera.position(),
        camera.fov.to_radians(),
        ortho,
    );
    // Particles (made and moved on the GPU, this view's own).
    view.particles = frame::particle_draws(scene, &pass, assets.db, assets.cache, 0, &|e| {
        !vis.is_hidden(scene, e)
    });
    // The scene's lightmap, a flat mirror in view, and realtime light probes.
    view.lightmap = state.lightmap();
    view.realtime_gi = frame::realtime_gi(scene, true);
    view.planar = frame::planar_reflection(scene, &pass, u32::MAX, &view);
    view.gi = frame::gi_requests(scene, &pass);
    // Lines and trails, facing this view.
    items.extend(frame::ribbon_draws(
        scene,
        &pass,
        assets.db,
        assets.cache,
        state,
        camera.position(),
        &|e| !vis.is_hidden(scene, e),
    ));
    // What's being dragged in, where it would land (it can't be picked: id 0).
    if let Some(g) = ghost {
        let mut extra = frame::free_view_items(
            g,
            &g.world_pass(),
            assets.db,
            assets.cache,
            state,
            &|_| false,
            camera.position(),
            camera.fov.to_radians(),
            ortho,
        );
        for it in &mut extra {
            it.id = 0;
        }
        items.extend(extra);
    }
    CameraDraw {
        view,
        items,
        resident: Vec::new(),
        rect: [0.0, 0.0, 1.0, 1.0],
        texture: None,
        entity: Entity::DANGLING,
    }
}

/// The scales the Game view's screenshots can be taken at.
pub const SHOT_SCALES: [f32; 4] = [0.5, 1.0, 2.0, 4.0];

/// The first `<stem> <n>.png` in `dir` that doesn't exist yet (counting from 1).
pub fn next_screenshot(dir: &std::path::Path, stem: &str) -> PathBuf {
    (1..)
        .map(|n| dir.join(format!("{stem} {n}.png")))
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(format!("{stem}.png")))
}

/// A model or prefab file in a scene of its own (its top entity at the origin), to show where
/// it would land while it's dragged.
fn ghost_scene(path: &std::path::Path, assets: &mut Assets) -> Option<Scene> {
    let guid = assets.db.guid(path)?.to_owned();
    let mut s = Scene::new("Ghost");
    match umbara_assets::AssetKind::of(path) {
        umbara_assets::AssetKind::Model => {
            let model = assets.cache.model_for_drawing(assets.db, &guid)?;
            let root = s.spawn("Model", None);
            crate::preview::spawn_model(&mut s, &guid, &model, root, false);
        }
        _ => {
            let text = std::fs::read_to_string(path).ok()?;
            let prefab = umbara_scene::prefab::Prefab::from_ron(&guid, &text).ok()?;
            umbara_scene::prefab::instantiate(&mut s, &prefab, None, None)?;
        }
    }
    Some(s)
}

/// An image without its background, from the same image drawn on black and on white (RGBA
/// bytes, sRGB-encoded): each pixel's opacity is how little it changed between them (the
/// background's own change, from the first pixel, counting as all of it), its colour as drawn
/// on black (already multiplied by its opacity, as egui takes images).
pub fn cut_out_pixels(black: &[u8], white: &[u8]) -> Vec<u8> {
    let bg = |img: &[u8]| [img[0], img[1], img[2]].map(f32::from);
    let (b0, w0) = (bg(black), bg(white));
    let span = (0..3)
        .map(|k| w0[k] - b0[k])
        .fold(0.0f32, f32::max)
        .max(1.0);
    let mut out = Vec::with_capacity(black.len());
    for (b, w) in black
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white.as_chunks::<4>().0)
    {
        let change = (0..3)
            .map(|k| f32::from(w[k]) - f32::from(b[k]))
            .fold(0.0f32, f32::max);
        let alpha = (1.0 - change / span).clamp(0.0, 1.0);
        let a = (alpha * 255.0).round() as u8;
        out.extend([b[0].min(a), b[1].min(a), b[2].min(a), a]);
    }
    out
}

/// What the Game view shows this frame, with frame generation: a frame drawn, or one made
/// between the last two drawn, or the last drawn again (after those made before it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameFrame {
    /// The game drawn, and `multiplier` - 1 frames made between it and the one before (none
    /// for 1): the first made shown, else the frame drawn.
    Draw { multiplier: u32 },
    /// The `i`th frame made between the last two drawn (the first, 0, was shown as it was
    /// drawn).
    Generated(usize),
    /// The frame drawn last.
    Drawn,
}

/// What the Game view showed: where the game is, whether it was pressed (to take the focus),
/// its size in pixels, and how many frames were made between it and the frame before
/// (`GameFrame::Draw`).
pub struct GameShown {
    pub rect: Rect,
    pub pressed: bool,
    pub size: [u32; 2],
    pub generated: usize,
    /// The GPU's time for the frame drawn and those made from it, when one was drawn and the
    /// GPU can tell.
    pub gpu_ms: Option<f32>,
}

/// The Game view: what the main camera sees, at `aspect`, with the stats on top if asked.
#[allow(clippy::too_many_arguments)]
pub fn game_ui(
    ui: &mut Ui,
    scene: &Scene,
    assets: &mut Assets,
    gpu: Option<&mut Gpu>,
    aspect: GameAspect,
    stats: Option<&mut GameStats>,
    ui_state: &umbara_runtime::ui::UiState,
    playing: bool,
    frame: GameFrame,
) -> GameShown {
    let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    let pressed = response.is_pointer_button_down_on();
    ui.painter().rect_filled(area, 0.0, Color32::BLACK);
    let rect = aspect.fit(area);
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.set_clip_rect(rect);
    let size = aspect.pixels(pixels(ui, rect));
    let dt = ui.ctx().input(|i| i.stable_dt);
    let mut gpu = gpu;
    // A frame made before, or the last drawn: shown as it is, without drawing (the game
    // didn't move on).
    let shown_before = match frame {
        GameFrame::Draw { .. } => None,
        GameFrame::Generated(i) => Some(Some(i)),
        GameFrame::Drawn => Some(None),
    };
    if let (Some(image), Some(g)) = (shown_before, gpu.as_deref_mut()) {
        let tex = image
            .and_then(|i| g.generated_texture(i))
            .or(g.textures[GAME_SLOT]);
        if tex.is_some() {
            show_image(ui, rect, tex);
            // (The interface's effects behind it from the frame drawn.)
            let ui_gpu = g.targets[GAME_SLOT]
                .as_ref()
                .map(|t| (g.state.clone(), t.texture().clone()));
            game_overlays(ui, scene, assets, rect, size, ui_state, ui_gpu);
            if let Some(st) = stats {
                stats_overlay(ui, rect, st);
            }
            return GameShown {
                rect,
                pressed,
                size,
                generated: 0,
                gpu_ms: None,
            };
        }
    }
    // What the game frame costs the CPU: preparing it and sending it to the GPU.
    let started = std::time::Instant::now();
    let _s = umbara_assets::profile::scope("Game View");
    let cams = match gpu.as_deref_mut() {
        Some(g) => frame::cameras(
            scene,
            assets.db,
            assets.cache,
            {
                // Static batching while the game plays (not while it's being edited).
                g.frames[GAME_SLOT].set_static_batching(playing);
                &mut g.frames[GAME_SLOT]
            },
            assets.graphics,
            FrameInput { size, dt },
            &|_| false,
        ),
        None => Vec::new(),
    };
    if cams.is_empty() {
        ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Display 1
No cameras rendering",
            egui::FontId::proportional(15.0),
            Color32::from_gray(200),
        );
        return GameShown {
            rect,
            pressed,
            size,
            generated: 0,
            gpu_ms: None,
        };
    };
    let mut gpu_ms = None;
    let mut draws = None;
    let mut occlusion_culled = 0;
    // The game's picture and where to draw the interface's own (text, effects) over it.
    let mut ui_gpu = None;
    let mut generated = 0;
    let tex = gpu.and_then(|g| {
        occlusion_culled = g.frames[GAME_SLOT].occlusion_culled();
        let mut tex = g.draw(GAME_SLOT, size, &cams);
        // Frame generation: the frames between the one before and this, the first shown now.
        let multiplier = match frame {
            GameFrame::Draw { multiplier } => multiplier,
            _ => 1,
        };
        if let Some(t) = g.targets[GAME_SLOT].as_mut() {
            if multiplier > 1 {
                generated = g.renderer.generate_frames(t, multiplier);
            } else {
                t.forget_generated();
            }
        }
        if generated > 0 {
            tex = g.generated_texture(0).or(tex);
        }
        gpu_ms = g.targets[GAME_SLOT].as_ref().and_then(|t| {
            let fg = t.frame_generation_gpu().0.filter(|_| generated > 0);
            t.gpu_ms().map(|ms| ms + fg.unwrap_or(0.0))
        });
        draws = g.targets[GAME_SLOT].as_ref().map(Target::draw_stats);
        ui_gpu = g.targets[GAME_SLOT]
            .as_ref()
            .map(|t| (g.state.clone(), t.texture().clone()));
        tex
    });
    let cpu_ms = started.elapsed().as_secs_f32() * 1000.0;
    show_image(ui, rect, tex);
    game_overlays(ui, scene, assets, rect, size, ui_state, ui_gpu);
    if let Some(st) = stats {
        let seen = frame::view_stats(&cams);
        st.entities = scene.world().len() as usize;
        st.draw_calls = seen.draws;
        st.triangles = seen.triangles;
        st.shadow_draws = seen.shadow_draws;
        st.occlusion_culled = occlusion_culled;
        st.draws = draws;
        st.resolution = size;
        // The screen's camera's (the first to the screen) internal size.
        st.rendered = cams
            .iter()
            .find(|c| c.texture.is_none())
            .map_or(size, |c| c.view.quality.internal_size(size));
        st.cpu_ms = cpu_ms;
        st.gpu_ms = gpu_ms;
        stats_overlay(ui, rect, st);
    }
    GameShown {
        rect,
        pressed,
        size,
        generated,
        gpu_ms,
    }
}

/// Over the game's image: the lines its scripts drew (Debug), through the main camera, and its
/// interface (`ui_gpu`: where to draw the interface's own effects over the picture).
fn game_overlays(
    ui: &mut Ui,
    scene: &Scene,
    assets: &mut Assets,
    rect: Rect,
    size: [u32; 2],
    ui_state: &umbara_runtime::ui::UiState,
    ui_gpu: Option<(egui_wgpu::RenderState, umbara_render::wgpu::Texture)>,
) {
    // What the game's scripts drew (Debug), through the main camera.
    let lines = debug_lines(ui.ctx());
    if !lines.is_empty()
        && let Some(cam) = scene.main_camera()
        && let Some(view) =
            umbara_scene::camera::CameraView::of(scene, cam, [rect.width(), rect.height()])
    {
        for l in lines.iter() {
            if let Some((a, b)) = view.segment_to_screen(l.from, l.to) {
                ui.painter().line_segment(
                    [rect.min + vec2(a.x, a.y), rect.min + vec2(b.x, b.y)],
                    Stroke::new(1.5, debug_color(l.color)),
                );
            }
        }
    }
    // The game's interface, over its image.
    let items = umbara_runtime::ui::layout(scene, [size[0] as f32, size[1] as f32], ui_state);
    if !items.is_empty() {
        let ctx = ui.ctx().clone();
        let id = egui::Id::new("game-ui-textures");
        let mut textures: umbara_runtime::ui::UiTextures =
            ctx.data_mut(|d| d.get_temp(id)).unwrap_or_default();
        textures.begin_frame();
        textures.gpu = false;
        if let Some((state, picture)) = &ui_gpu {
            use umbara_runtime::ui::gpu;
            let mut r = state.renderer.write();
            gpu::install(&mut r, &state.device, state.target_format);
            gpu::set_backdrop(
                &mut r,
                Some(gpu::Backdrop {
                    texture: picture.clone(),
                    area: rect,
                    frame: textures.frame,
                }),
            );
            textures.gpu = true;
        }
        let to_points = rect.width() / (size[0].max(1) as f32);
        let mut ui_assets = umbara_runtime::ui::UiAssetsFrom {
            ctx: &ctx,
            textures: &mut textures,
            src: assets.db,
            cache: assets.cache,
        };
        umbara_runtime::ui::paint(&items, ui.painter(), rect.min, to_points, &mut ui_assets);
        ctx.data_mut(|d| d.insert_temp(id, textures));
    }
}

fn stats_overlay(ui: &Ui, rect: Rect, st: &GameStats) {
    let lines = st.lines();
    let font = egui::FontId::monospace(11.5);
    let line_h = 16.0;
    let size = vec2(210.0, 12.0 + line_h * lines.len() as f32);
    let panel = Rect::from_min_size(pos2(rect.right() - size.x - 10.0, rect.top() + 10.0), size);
    let p = ui.painter();
    p.rect_filled(panel, 6.0, Color32::from_black_alpha(170));
    for (i, l) in lines.iter().enumerate() {
        p.text(
            pos2(panel.left() + 10.0, panel.top() + 6.0 + line_h * i as f32),
            egui::Align2::LEFT_TOP,
            l,
            font.clone(),
            Color32::from_gray(230),
        );
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A GPU as the editor's window has, made without one (`None`: no GPU here).
    pub(crate) fn test_gpu() -> Option<Gpu> {
        let setup = egui_kittest::wgpu::default_wgpu_setup();
        let instance = pollster::block_on(setup.new_instance());
        let state = pollster::block_on(egui_wgpu::RenderState::create(
            &egui_wgpu::WgpuConfiguration {
                wgpu_setup: setup,
                ..Default::default()
            },
            &instance,
            None,
            egui_wgpu::RendererOptions::default(),
        ))
        .ok()?;
        Some(Gpu::new(&state))
    }

    /// Everything selected in a big scene (Ctrl+A): the outlines put a bounded number of
    /// vertices on screen, whatever the selection, and each selected mesh still gets one.
    #[test]
    fn outlining_a_big_selection_takes_a_bounded_number_of_points() {
        let mut scene = Scene::new("t");
        let mut shown: Vec<Entity> = (0..20_000)
            .map(|k| scene.spawn(&format!("Rock {k}"), None))
            .collect();
        let mesh = Arc::new(umbara_assets::modeling::sphere(1.0, 96, 64));
        assert!(mesh.positions.len() >= 6000);
        let selected: umbara_scene::EntitySet = shown.iter().copied().collect();
        // Not shown: no outline.
        let hidden = scene.spawn("Hidden", None);
        let projected = std::cell::Cell::new(0usize);
        let project = |p: Vec3| {
            projected.set(projected.get() + 1);
            Some(pos2(p.x * 100.0, p.y * 100.0))
        };
        let mut all: umbara_scene::EntitySet = selected.clone();
        all.insert(hidden);
        let found = outlines(
            &shown,
            &all,
            &mut |_| Some((mesh.clone(), Mat4::IDENTITY)),
            &project,
        );
        assert_eq!(found.len(), shown.len(), "one each");
        assert!(found.iter().all(|h| h.len() >= 3));
        assert!(
            projected.get() <= OUTLINE_POINTS + 8 * shown.len(),
            "{} points",
            projected.get()
        );
        // A few selected: each outlined from its vertices, as before.
        shown.truncate(3);
        projected.set(0);
        let found = outlines(
            &shown,
            &selected,
            &mut |_| Some((mesh.clone(), Mat4::IDENTITY)),
            &project,
        );
        assert_eq!(found.len(), 3);
        assert!(projected.get() >= 3 * 6000, "{} points", projected.get());
    }

    /// A thumbnail drawn again at its size keeps its texture (it isn't registered with egui
    /// once more); at another size the old one is let go.
    #[test]
    fn thumbnails_drawn_again_keep_their_texture() {
        let Some(mut gpu) = test_gpu() else {
            return; // No GPU here.
        };
        let scene = Scene::default_3d("t");
        let db = AssetDb::default();
        let mut cache = AssetCache::default();
        let graphics = GraphicsSettings::default();
        let mut assets = Assets {
            db: &db,
            cache: &mut cache,
            graphics: &graphics,
        };
        let registered = |gpu: &Gpu, id: Option<egui::TextureId>| {
            id.is_some_and(|id| gpu.state.renderer.read().texture(&id).is_some())
        };
        let a = gpu.thumbnail("k", 1, &scene, &mut assets, [16, 16], false);
        assert!(registered(&gpu, a));
        let b = gpu.thumbnail("k", 2, &scene, &mut assets, [16, 16], false);
        assert_eq!(a, b, "the same texture, drawn again");
        let c = gpu.thumbnail("k", 3, &scene, &mut assets, [32, 32], false);
        assert!(registered(&gpu, c));
        assert!(!registered(&gpu, a), "the old size's texture is let go");
        // Nothing to draw it with (no camera): nothing kept.
        let empty = Scene::new("empty");
        assert_eq!(
            gpu.thumbnail("k", 4, &empty, &mut assets, [32, 32], false),
            None
        );
        assert!(!registered(&gpu, c), "let go");
        // Made, it keeps its image alone (not a view's every image); the project closed,
        // nothing.
        let d = gpu.thumbnail("k", 5, &scene, &mut assets, [32, 32], false);
        assert!(registered(&gpu, d));
        assert!(
            gpu.thumbs
                .get("k")
                .is_some_and(|t| t.target.holds_image_only())
        );
        gpu.forget_thumbnails();
        assert!(gpu.thumbs.is_empty());
        assert!(!registered(&gpu, d), "let go");
    }

    /// Thumbnails cut out: what stays as it was on black and on white is solid, what changed
    /// as much as the background is gone, an edge between is partly see-through.
    #[test]
    fn thumbnails_lose_their_background() {
        // Background (black/white, white tonemapped to 230), a red part, a half-covered edge.
        let black = [0, 0, 0, 255, 200, 20, 20, 255, 100, 10, 10, 255];
        let white = [230, 230, 230, 255, 200, 20, 20, 255, 215, 125, 125, 255];
        let out = cut_out_pixels(&black, &white);
        assert_eq!(&out[0..4], &[0, 0, 0, 0], "the background, gone");
        assert_eq!(&out[4..8], &[200, 20, 20, 255], "the model, as it is");
        let edge = out[11];
        assert!((120..=135).contains(&edge), "half: {edge}");
        assert!(out[8] <= edge, "premultiplied");
    }

    /// Focused on something close, the Scene view still sees kilometres away (a circuit's
    /// mountains weren't drawn past 2 km, and the sky showed through them).
    #[test]
    fn the_scene_view_sees_far_however_close_it_is_focused() {
        let rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 450.0));
        for distance in [0.5, 10.0, 200.0, 5000.0] {
            let cam = EditorCamera {
                distance,
                ..Default::default()
            };
            let [near, far] = cam.proj(rect).near_far;
            assert!(far >= SCENE_VIEW_FAR, "at {distance} m: far {far}");
            assert!(near <= 1.0 && near > 0.0, "near {near}");
        }
    }

    /// Screenshots are numbered after the scene, never over an earlier one.
    #[test]
    fn screenshots_take_the_next_free_name() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("umbara-shots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        assert_eq!(next_screenshot(&dir, "Main"), dir.join("Main 1.png"));
        std::fs::write(dir.join("Main 1.png"), b"")?;
        std::fs::write(dir.join("Main 2.png"), b"")?;
        assert_eq!(next_screenshot(&dir, "Main"), dir.join("Main 3.png"));
        assert_eq!(next_screenshot(&dir, "Level"), dir.join("Level 1.png"));
        std::fs::remove_dir_all(&dir)
    }

    /// Two cubes one behind the other: a click picks the front one, then, when it can't be
    /// picked, the one behind it; nothing in the empty corner.
    #[test]
    fn clicks_pick_by_the_gpus_id_buffer() {
        use umbara_render::wgpu;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return; // No GPU here.
        };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
        else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let mut scene = Scene::new("t");
        let front = scene.spawn("Front", None);
        let back = scene.spawn("Back", None);
        let Some(cube) = umbara_assets::mesh::builtin("cube") else {
            unreachable!()
        };
        let item = |e: Entity, z: f32| umbara_render::DrawItem {
            mesh_key: "builtin:cube".into(),
            mesh: cube.clone(),
            material: std::sync::Arc::new(umbara_render::Material {
                key: "m".into(),
                ..Default::default()
            }),
            model: Mat4::from_translation(Vec3::new(0.0, 0.0, z)),
            prev_model: Mat4::IDENTITY,
            tint: [1.0; 4],
            cast_shadows: false,
            receive_shadows: false,
            receive_decals: false,
            id: frame::entity_id(e),
            skin: None,
            light: None,
            lightmap: None,
            shadow_only: false,
            layer: 0,
            light_layers: u8::MAX,
            probe_anchor: None,
        };
        let items = vec![item(back, -3.0), item(front, 0.0)];
        let proj = glam::camera::rh::proj::directx::perspective(0.8, 1.0, 0.1, 100.0);
        let view = umbara_render::View::new(
            Mat4::from_translation(Vec3::new(0.0, 0.0, -4.0)),
            proj,
            false,
            0.1,
            100.0,
        );
        let mut vis = Visibility::default();
        let at = |r: &mut Renderer, vis: &Visibility, p: [u32; 2]| {
            pick_by_id(r, &view, &items, [64, 64], p, &scene, vis)
        };
        assert_eq!(at(&mut renderer, &vis, [32, 32]), Some(front));
        assert_eq!(at(&mut renderer, &vis, [1, 1]), None);
        vis.toggle_pickable(&[scene.id(front)]);
        assert_eq!(
            at(&mut renderer, &vis, [32, 32]),
            Some(back),
            "seen through"
        );
    }

    #[test]
    fn the_game_view_keeps_its_aspect_with_bars() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 500.0));
        assert_eq!(GameAspect::Free.fit(area), area);
        // Wider than 16:9: bars left and right.
        let r = GameAspect::Ratio(16, 9).fit(area);
        assert!((r.height() - 500.0).abs() < 1.0 && (r.width() - 888.9).abs() < 1.0);
        assert!((r.center().x - 500.0).abs() < 1.0);
        // Portrait: bars left and right, a narrow column.
        let r = GameAspect::Resolution(1080, 1920).fit(area);
        assert!((r.width() / r.height() - 0.5625).abs() < 0.01);
        // Narrower than 21:9: bars above and below.
        let r = GameAspect::Ratio(21, 9).fit(area);
        assert!((r.width() - 1000.0).abs() < 1.0 && r.height() < 500.0);
        // A resolution draws at its own size; the rest at the screen's.
        assert_eq!(
            GameAspect::Resolution(1920, 1080).pixels([800, 450]),
            [1920, 1080]
        );
        assert_eq!(GameAspect::Ratio(16, 9).pixels([800, 450]), [800, 450]);
        assert_eq!(GameAspect::Ratio(16, 9).label(), "16:9 Aspect");
    }

    #[test]
    fn stats_read_well() {
        let st = GameStats {
            fps: Some(59.6),
            cpu_ms: 1.234,
            gpu_ms: Some(2.5),
            entities: 5,
            draw_calls: 3,
            triangles: 1234567,
            shadow_draws: 0,
            occlusion_culled: 0,
            draws: None,
            resolution: [1920, 1080],
            rendered: [1920, 1080],
            physics: None,
            frame_generation: 1,
        };
        let lines = st.lines();
        assert_eq!(lines[2], "Resolution: 1920×1080");
        let scaled = GameStats {
            rendered: [960, 540],
            ..st
        };
        assert_eq!(scaled.lines()[2], "Resolution: 1920×1080 (from 960×540)");
        assert_eq!(lines[0], "60 FPS (16.8 ms)");
        assert_eq!(lines[1], "CPU: 1.23 ms  GPU: 2.50 ms");
        assert_eq!(lines[5], "Triangles: 1,234,567");
        assert_eq!(lines.len(), 6, "no physics lines when not playing");
        // Culling: the shadow-only draws beside the draw calls, and what occlusion left out.
        let culled = GameStats {
            shadow_draws: 12,
            occlusion_culled: 40,
            ..st
        };
        let lines = culled.lines();
        assert_eq!(lines[4], "Objects: 3 (+12 shadows only)");
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Occlusion culled: 40")
        );
        // What the renderer drew: its draws and calls, and what GPU occlusion left out
        // added to the baked culling's.
        let mut d = umbara_render::DrawStats::default();
        d.main.draws = 40;
        d.main.calls = 40;
        d.main.pipelines = 6;
        d.shadows.draws = 90;
        d.shadows.calls = 30;
        d.shadows.pipelines = 4;
        d.occluded = 2;
        let drawn = GameStats {
            draws: Some(d),
            occlusion_culled: 40,
            ..st
        };
        let lines = drawn.lines();
        assert_eq!(lines[6], "Draws: 40 (+90 shadows)");
        assert_eq!(lines[7], "Calls: 70  Pipelines: 10");
        assert_eq!(lines[8], "Occlusion culled: 42");
        let idle = GameStats {
            fps: None,
            gpu_ms: None,
            ..st
        };
        assert_eq!(idle.lines()[0], "FPS: while playing");
        // Frame generation: the frames shown for each drawn, and how many are drawn.
        let generated = GameStats {
            frame_generation: 3,
            fps: Some(120.0),
            ..st
        };
        assert_eq!(generated.lines()[2], "Frame Generation: 3x (40 drawn)");
        assert_eq!(generated.lines()[3], "Resolution: 1920×1080");
        assert!(idle.lines()[1].ends_with("GPU: n/a"));
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1000), "1,000");
    }

    fn test_view() -> Proj {
        let cam = EditorCamera {
            pivot: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
            ..Default::default()
        };
        cam.proj(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)))
    }

    /// Grabbing any of the three rings anywhere, from an angle, and dragging along it turns
    /// the grabbed point towards the pointer: rings follow the mouse, whatever the axis.
    /// A move arrow is grabbed along a generous band and anywhere near its tip.
    #[test]
    fn move_arrows_are_easy_to_grab() {
        let cam = EditorCamera {
            pivot: Vec3::ZERO,
            yaw: 0.6,
            pitch: -0.4,
            distance: 10.0,
            ..Default::default()
        };
        let view = cam.proj(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let handles = vec![Handle {
            kind: HandleKind::Move,
            axis: 0,
            dir: Vec3::X,
            world: vec![Vec3::ZERO, Vec3::X * 2.0],
        }];
        let (Some(a), Some(b)) = (view.project(Vec3::ZERO), view.project(Vec3::X * 2.0)) else {
            unreachable!("in view");
        };
        let side = (b - a).normalized().rot90();
        let mid = a + (b - a) * 0.5;
        assert_eq!(SceneView::hit(&handles, &view, mid + side * 10.0), Some(0));
        assert_eq!(
            SceneView::hit(&handles, &view, b + (b - a).normalized() * 12.0),
            Some(0)
        );
        assert_eq!(SceneView::hit(&handles, &view, mid + side * 30.0), None);
    }

    /// The move tool has squares between its arrows and one in the middle; a square is
    /// grabbed anywhere inside it, and dragging moves in its plane only.
    #[test]
    fn plane_squares_move_in_their_plane() {
        let cam = EditorCamera {
            pivot: Vec3::ZERO,
            yaw: 0.6,
            pitch: -0.5,
            distance: 10.0,
            ..Default::default()
        };
        let view = cam.proj(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        let f = GizmoFrame {
            pivot: Vec3::ZERO,
            axes: Quat::IDENTITY,
            scale_axes: Quat::IDENTITY,
        };
        let handles = SceneView::default().handles(f, Tool::Move, &view);
        let kinds = |k| handles.iter().filter(|h| h.kind == k).count();
        assert_eq!(
            (
                kinds(HandleKind::Move),
                kinds(HandleKind::MovePlane),
                kinds(HandleKind::MoveView)
            ),
            (3, 3, 1)
        );
        // The XZ square (its normal Y): grabbed at its middle.
        let Some(i) = handles
            .iter()
            .position(|h| h.kind == HandleKind::MovePlane && h.axis == 1)
        else {
            unreachable!()
        };
        let middle = handles[i].world[..4].iter().copied().sum::<Vec3>() / 4.0;
        let Some(grab) = view.project(middle) else {
            unreachable!("in view")
        };
        assert_eq!(SceneView::hit(&handles, &view, grab), Some(i));
        let (Some(a), Some(b)) = (
            ray_plane(&view, grab, Vec3::ZERO, Vec3::Y),
            ray_plane(&view, grab + vec2(40.0, 25.0), Vec3::ZERO, Vec3::Y),
        ) else {
            unreachable!("the floor plane is in view")
        };
        let moved = b - a;
        assert!(moved.y.abs() < 1e-4 && moved.length() > 0.1, "{moved}");
        // The centre square is grabbed before anything else there.
        let Some(c) = view.project(Vec3::ZERO) else {
            unreachable!()
        };
        let hit = SceneView::hit(&handles, &view, c).map(|i| handles[i].kind);
        assert_eq!(hit, Some(HandleKind::MoveView));
    }

    /// What's dragged in lands on the surface under the pointer, its face's normal up: on a
    /// cube turned 45° about Z, the face it meets leans that way.
    #[test]
    fn drops_land_on_surfaces_facing_their_normal() {
        let mut scene = Scene::new("t");
        let e = scene.spawn("Slope", None);
        scene.insert(e, MeshRenderer::default());
        scene.set_transform(
            e,
            Transform {
                rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_4),
                ..Default::default()
            },
        );
        let db = AssetDb::default();
        let mut cache = AssetCache::default();
        let graphics = GraphicsSettings::default();
        let mut assets = Assets {
            db: &db,
            cache: &mut cache,
            graphics: &graphics,
        };
        let vis = Visibility::default();
        let hit = surface_hit(
            &scene,
            &vis,
            &mut assets,
            Vec3::new(0.2, 5.0, 0.0),
            Vec3::NEG_Y,
        );
        let Some((at, up)) = hit else {
            unreachable!("the cube is under the ray")
        };
        // Right of the diamond's top: the face leaning right.
        let lean = Vec3::new(1.0, 1.0, 0.0).normalize();
        assert!(up.distance(lean) < 1e-3, "{up}");
        assert!(at.y > 0.4 && at.y < 0.75, "{at}");
        assert!(
            surface_hit(
                &scene,
                &vis,
                &mut assets,
                Vec3::new(5.0, 5.0, 0.0),
                Vec3::NEG_Y
            )
            .is_none()
        );
    }

    #[test]
    fn rotation_rings_follow_the_pointer() {
        let cam = EditorCamera {
            pivot: Vec3::ZERO,
            yaw: 0.6,
            pitch: -0.4,
            distance: 10.0,
            ..Default::default()
        };
        let view = cam.proj(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)));
        for (axis, (dir, u, v)) in [
            (Vec3::X, Vec3::Y, Vec3::Z),
            (Vec3::Y, Vec3::Z, Vec3::X),
            (Vec3::Z, Vec3::X, Vec3::Y),
        ]
        .into_iter()
        .enumerate()
        {
            let world: Vec<Vec3> = (0..=48)
                .map(|k| {
                    let a = k as f32 / 48.0 * std::f32::consts::TAU;
                    (u * a.cos() + v * a.sin()) * 2.0
                })
                .collect();
            let h = Handle {
                kind: HandleKind::Rotate,
                axis,
                dir,
                world: world.clone(),
            };
            for &point in world.iter().step_by(6) {
                let Some(grab) = view.project(point) else {
                    continue;
                };
                let t = ring_tangent(&view, Vec3::ZERO, &h, grab);
                let pointer = grab + t * 20.0;
                // What the drag does: degrees along the tangent.
                let deg = (pointer - grab).dot(t) * 0.8;
                let turned = Quat::from_axis_angle(dir, deg.to_radians()) * point;
                let Some(moved) = view.project(turned) else {
                    continue;
                };
                if (moved - grab).length() < 1.0 {
                    continue; // Edge on there: it barely moves on screen.
                }
                assert!(
                    (moved - grab).dot(pointer - grab) > 0.0,
                    "axis {axis}, at {point}: the ring turns the other way"
                );
            }
        }
    }

    #[test]
    fn the_pivot_lands_in_the_middle() {
        let view = test_view();
        let p = view.project(Vec3::ZERO);
        assert!(
            p.is_some_and(|p| p.distance(pos2(400.0, 300.0)) < 0.01),
            "{p:?}"
        );
        // Up in the world is up on screen; behind the camera is nowhere.
        assert!(view.project(Vec3::Y).is_some_and(|p| p.y < 300.0));
        assert!(view.project(Vec3::new(0.0, 0.0, 20.0)).is_none());
    }

    #[test]
    fn the_isometric_view_keeps_sizes_and_shows_the_middle() {
        let mut cam = EditorCamera {
            pivot: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
            orthographic: true,
            ..Default::default()
        };
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let near = cam.proj(rect).project(Vec3::new(1.0, 0.0, 3.0));
        let far = cam.proj(rect).project(Vec3::new(1.0, 0.0, -30.0));
        // Same x whatever the depth: no perspective.
        assert!(near.zip(far).is_some_and(|(a, b)| (a.x - b.x).abs() < 0.01));
        cam.two_d = true;
        assert_eq!(cam.forward(), Vec3::NEG_Z);
    }

    #[test]
    fn the_ray_through_the_middle_hits_the_cube() {
        let view = test_view();
        let (o, d) = view.ray(pos2(400.0, 300.0));
        let Some(cube) = umbara_assets::mesh::builtin("cube") else {
            unreachable!()
        };
        let t = cube.ray_hit(o, d);
        let eye_to_near = o.distance(Vec3::new(0.0, 0.0, 10.0));
        assert!(
            t.is_some_and(|t| (t - (9.5 - eye_to_near)).abs() < 0.01),
            "{t:?}"
        );
    }

    #[test]
    fn segments_are_cut_at_the_near_plane() {
        let view = test_view();
        assert!(
            view.segment(Vec3::ZERO, Vec3::new(0.0, 0.0, 50.0))
                .is_some()
        );
        assert!(
            view.segment(Vec3::new(0.0, 0.0, 20.0), Vec3::new(0.0, 0.0, 30.0))
                .is_none()
        );
    }

    #[test]
    fn hull_of_a_square_and_its_centre() {
        let hull = convex_hull(vec![
            pos2(0.0, 0.0),
            pos2(1.0, 0.0),
            pos2(1.0, 1.0),
            pos2(0.0, 1.0),
            pos2(0.5, 0.5),
        ]);
        assert_eq!(hull.len(), 4);
    }

    #[test]
    fn snapping_rounds_to_the_increment() {
        assert_eq!(snap(0.37, 0.25), 0.25);
        assert_eq!(snap(0.38, 0.25), 0.5);
        assert_eq!(snap(-22.0, 15.0), -15.0);
        assert_eq!(snap(0.3, 0.0), 0.3);
    }

    fn starts(scene: &Scene, list: &[Entity]) -> Vec<Start> {
        list.iter()
            .map(|&e| Start {
                entity: e,
                world: scene.global_matrix(e),
                local: scene.transform(e),
                parent: scene
                    .parent(e)
                    .map_or(Mat4::IDENTITY, |p| scene.global_matrix(p)),
            })
            .collect()
    }

    #[test]
    fn moving_several_moves_each_in_the_world_whatever_its_parent() {
        let mut s = Scene::new("t");
        let parent = s.spawn("parent", None);
        s.set_transform(
            parent,
            Transform {
                position: Vec3::new(10.0, 0.0, 0.0),
                rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                scale: Vec3::ONE,
            },
        );
        let a = s.spawn("a", Some(parent));
        let b = s.spawn("b", None);
        let st = starts(&s, &[a, b]);
        apply_op(&mut s, &st, Vec3::ZERO, Op::Move(Vec3::X), false);
        let world = |e| s.global_matrix(e).transform_point3(Vec3::ZERO);
        assert!(world(a).abs_diff_eq(Vec3::new(11.0, 0.0, 0.0), 1e-4));
        assert!(world(b).abs_diff_eq(Vec3::X, 1e-4));
    }

    #[test]
    fn rotating_around_the_centre_turns_positions_too() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let b = s.spawn("b", None);
        s.set_transform(a, Transform::from_position(Vec3::new(-1.0, 0.0, 0.0)));
        s.set_transform(b, Transform::from_position(Vec3::new(1.0, 0.0, 0.0)));
        let st = starts(&s, &[a, b]);
        let quarter = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        apply_op(&mut s, &st, Vec3::ZERO, Op::Rotate(quarter), true);
        assert!(
            s.transform(b)
                .position
                .abs_diff_eq(Vec3::new(0.0, 0.0, -1.0), 1e-4)
        );
        assert!(s.transform(a).rotation.abs_diff_eq(quarter, 1e-4));
        // Scaling evenly around the centre spreads them.
        let st = starts(&s, &[a, b]);
        apply_op(&mut s, &st, Vec3::ZERO, Op::ScaleAll(2.0), true);
        assert!(
            s.transform(b)
                .position
                .abs_diff_eq(Vec3::new(0.0, 0.0, -2.0), 1e-4)
        );
        assert_eq!(s.transform(b).scale, Vec3::splat(2.0));
    }
}
