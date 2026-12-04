//! Screenshots: a scene drawn as the game shows it (its cameras and its interface) at any
//! size, read back as an image.

use umbara_assets::{AssetCache, AssetSource, ImageData};
use umbara_render::{COLOR_FORMAT, Renderer, Target, wgpu};
use umbara_scene::Scene;
use umbara_scene::settings::GraphicsSettings;

use crate::frame::{self, FrameInput, FrameState};
use crate::ui::{self, UiPainter, UiState};

/// The scene's cameras at `size` pixels and its interface over them, as RGBA. Drawn a few
/// times first, so temporal effects (anti-aliasing, exposure) settle; with realtime global
/// illumination or realtime light probes, as many times as their light takes to settle (see
/// [`SETTLE_TRACED`]). `None` when nothing could be read back.
#[allow(clippy::too_many_arguments)]
pub fn capture(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    graphics: &GraphicsSettings,
    size: [u32; 2],
) -> Option<ImageData> {
    capture_at(
        renderer, device, queue, scene, src, cache, graphics, size, 0.0,
    )
}

/// [`capture`] at `time` seconds of the game: what shaders that move with time show then.
#[allow(clippy::too_many_arguments)]
pub fn capture_at(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    graphics: &GraphicsSettings,
    size: [u32; 2],
    time: f32,
) -> Option<ImageData> {
    capture_with_stats(
        renderer, device, queue, scene, src, cache, graphics, size, time,
    )
    .map(|(img, _)| img)
}

/// What a captured frame drew through its screen's cameras.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureStats {
    /// Objects in its cameras' views (their frustums), and their triangles.
    pub objects: usize,
    pub triangles: usize,
    /// Objects baked occlusion culling left out (or drew only the shadow of).
    pub occlusion_culled: usize,
    /// Static batches, and the entities they hold.
    pub batches: usize,
    pub batched: usize,
    /// The meshes with the most triangles in view: each mesh's key, how many times it's
    /// drawn and its triangles all told, the most first (at most 10).
    pub heaviest: Vec<(String, usize, usize)>,
}

/// [`capture_at`], and what the frame drew.
#[allow(clippy::too_many_arguments)]
pub fn capture_with_stats(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    graphics: &GraphicsSettings,
    size: [u32; 2],
    time: f32,
) -> Option<(ImageData, CaptureStats)> {
    let mut stats = CaptureStats::default();
    let size = [size[0].max(1), size[1].max(1)];
    let mut target = Target::new(device, size);
    // What traces light builds the scene's hierarchy for it now, not over the next frames.
    renderer.build_rays_at_once(true);
    // The particle systems' last moments first (the capture's views have never simulated
    // them): their particles as the game had them, not as if they'd just started.
    let replay = frame::particles_replay(scene, 4.0);
    let steps = (replay * 30.0).ceil() as u32;
    // The last of the frames drawn is at `time`.
    // Traced light and reflections add up over frames: more of them before it.
    let settle = if traces_light(scene) || graphics.ray_tracing {
        SETTLE_TRACED
    } else {
        8
    };
    let mut state = FrameState::at((time - settle as f32 / 60.0 - replay as f32).max(0.0));
    // As the game draws: static batches made.
    state.set_static_batching(true);
    for i in 0..steps {
        state.set_particles_back(replay * f64::from(steps - i) / f64::from(steps));
        let cams = frame::cameras(
            scene,
            src,
            cache,
            &mut state,
            graphics,
            FrameInput {
                size,
                dt: (replay / f64::from(steps)) as f32,
            },
            &|_| false,
        );
        frame::draw(renderer, &mut target, &mut state, &cams);
    }
    state.set_particles_back(0.0);
    for k in 0..settle {
        let cams = frame::cameras(
            scene,
            src,
            cache,
            &mut state,
            graphics,
            FrameInput {
                size,
                dt: 1.0 / 60.0,
            },
            &|_| false,
        );
        if k == settle - 1 {
            stats = frame_stats(&cams, &state);
        }
        frame::draw(renderer, &mut target, &mut state, &cams);
    }
    let items = ui::layout(scene, [size[0] as f32, size[1] as f32], &UiState::default());
    if !items.is_empty() {
        let mut painter = UiPainter::new(device, COLOR_FORMAT);
        painter.paint(
            device,
            queue,
            target.srgb_view(),
            size,
            &items,
            src,
            cache,
            Some(target.texture()),
        );
    }
    renderer.build_rays_at_once(false);
    renderer.read_pixels(&target).map(|img| (img, stats))
}

/// The frames a capture draws when the scene traces its light (realtime global illumination,
/// realtime light probes): each frame bounces it once more and keeps most of the last's (0.9
/// by default), so it takes a second and a half of frames to come within a percent or so of
/// what the game shows after a while.
pub const SETTLE_TRACED: u32 = 90;

/// Whether the scene traces its light as it runs: realtime global illumination, or a
/// realtime light probe group.
fn traces_light(scene: &Scene) -> bool {
    use umbara_scene::components::{LightProbeGroup, LightProbeMode};
    scene.settings.realtime_gi.enabled
        || scene.walk().into_iter().any(|e| {
            scene
                .get::<LightProbeGroup>(e)
                .is_some_and(|g| g.enabled && g.mode == LightProbeMode::Realtime)
                && scene.active_in_hierarchy(e)
        })
}

/// What the screen's cameras draw: the objects in their frustums and their triangles (not
/// those drawn only for their shadow), and what culling and batching did.
fn frame_stats(cams: &[frame::CameraDraw], state: &FrameState) -> CaptureStats {
    let mut stats = CaptureStats::default();
    let screen = || cams.iter().filter(|c| c.texture.is_none());
    let seen = frame::view_stats(screen());
    (stats.objects, stats.triangles) = (seen.draws, seen.triangles);
    let mut meshes: std::collections::HashMap<&str, (usize, usize)> = Default::default();
    for c in screen() {
        let planes = frame::view_planes(c.view.proj * c.view.view);
        for item in c.items.iter().filter(|i| !i.shadow_only) {
            if frame::item_in_view(&planes, item) {
                let m = meshes.entry(&item.mesh_key).or_default();
                m.0 += 1;
                m.1 += item.mesh.indices.len() / 3;
            }
        }
    }
    let mut heaviest: Vec<(String, usize, usize)> = meshes
        .into_iter()
        .map(|(k, (n, t))| (k.to_owned(), n, t))
        .collect();
    heaviest.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    heaviest.truncate(10);
    stats.heaviest = heaviest;
    stats.occlusion_culled = state.occlusion_culled();
    (stats.batches, stats.batched) = state.static_batches();
    stats
}

/// The interface of `scene` alone, laid out on a `size` screen over a plain `background`
/// (linear RGBA): to look at a layout without drawing the world.
#[allow(clippy::too_many_arguments)]
pub fn capture_ui(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    size: [u32; 2],
    background: [f32; 4],
) -> Option<ImageData> {
    let size = [size[0].max(1), size[1].max(1)];
    let target = Target::new(device, size);
    let mut painter = UiPainter::new(device, COLOR_FORMAT);
    let [r, g, b, a] = background.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    painter.paint_with(device, queue, target.srgb_view(), size, |p, screen| {
        p.rect_filled(
            screen,
            0.0,
            egui::Color32::from_rgba_unmultiplied(r, g, b, a),
        );
    });
    let items = ui::layout(scene, [size[0] as f32, size[1] as f32], &UiState::default());
    painter.paint(
        device,
        queue,
        target.srgb_view(),
        size,
        &items,
        src,
        cache,
        Some(target.texture()),
    );
    renderer.read_pixels(&target)
}

/// A size `scale` times `size`, kept within what a GPU texture can hold (`max` a side).
pub fn scaled(size: [u32; 2], scale: f32, max: u32) -> [u32; 2] {
    let s = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    let (w, h) = (s(size[0]), s(size[1]));
    let fit = (max as f32 / w.max(h) as f32).min(1.0);
    [
        ((w as f32 * fit) as u32).max(1),
        ((h as f32 * fit) as u32).max(1),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No assets: the engine's font is all the text needs.
    struct NoAssets;

    impl AssetSource for NoAssets {
        fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, g: &str) -> Result<ImageData, String> {
            Err(g.to_owned())
        }
        fn load_material(&self, g: &str) -> Result<umbara_assets::MaterialData, String> {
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

    /// Small text keeps its thin strokes wherever they fall between pixels: a hyphen at 11
    /// pixels, moved down a tenth of a pixel at a time, is always there (drawn on the GPU;
    /// skipped without one).
    #[test]
    fn small_text_keeps_its_thin_strokes() {
        use umbara_scene::components::{Canvas, UiRect, UiText};
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
        else {
            return;
        };
        let mut renderer = Renderer::new(&device, &queue);
        let (w, h) = (240u32, 60u32);
        let mut scene = Scene::new("t");
        let canvas = scene.spawn("Canvas", None);
        scene.insert(
            canvas,
            Canvas {
                reference_width: w as f32,
                reference_height: h as f32,
                ..Default::default()
            },
        );
        for k in 0..10 {
            let e = scene.spawn("Hyphen", Some(canvas));
            scene.insert(
                e,
                UiRect {
                    anchor_min: glam::Vec2::ZERO,
                    anchor_max: glam::Vec2::ZERO,
                    pivot: glam::Vec2::splat(0.5),
                    position: glam::Vec2::new(24.0 * k as f32 + 12.0, 30.0 + 0.1 * k as f32),
                    size: glam::Vec2::new(24.0, 24.0),
                },
            );
            scene.insert(
                e,
                UiText {
                    text: "-".to_owned(),
                    font_size: 11.0,
                    align: umbara_scene::components::TextAlign::Center,
                    vertical_align: umbara_scene::components::TextVAlign::Middle,
                    ..Default::default()
                },
            );
        }
        let mut cache = AssetCache::default();
        let Some(img) = capture_ui(
            &mut renderer,
            &device,
            &queue,
            &scene,
            &NoAssets,
            &mut cache,
            [w, h],
            [0.0, 0.0, 0.0, 1.0],
        ) else {
            unreachable!("readback works")
        };
        for k in 0..10u32 {
            let brightest = (24 * k..24 * k + 24)
                .flat_map(|x| (0..h).map(move |y| (x, y)))
                .map(|(x, y)| img.rgba[((y * w + x) * 4) as usize])
                .max()
                .unwrap_or(0);
            assert!(brightest > 110, "hyphen {k}: at most {brightest}");
        }
    }

    /// The text shader knows how far the atlas' field reaches.
    #[test]
    fn the_text_shader_knows_the_fields_reach() {
        let shader = include_str!("ui/ui_text.wgsl");
        let range = crate::text::atlas::RANGE;
        assert!(shader.contains(&format!("const RANGE: f32 = {range:.1};")));
    }

    #[test]
    fn scaled_sizes_stay_within_the_gpus_limit() {
        assert_eq!(scaled([1920, 1080], 2.0, 8192), [3840, 2160]);
        assert_eq!(scaled([1920, 1080], 0.5, 8192), [960, 540]);
        assert_eq!(scaled([1920, 1080], 8.0, 8192), [8192, 4608]);
    }
}
