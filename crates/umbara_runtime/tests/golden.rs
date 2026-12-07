//! Golden images: scenes drawn as a game draws them, compared with the images in
//! `tests/golden/` (within a tolerance: GPUs differ in their last bits). Skipped without a
//! GPU. `UMBARA_GOLDEN=update cargo test -p umbara_runtime --test golden` writes them again
//! after an intended change.

use std::path::PathBuf;

use umbara_assets::{
    AssetCache, AssetSource, ImageData, MaterialData, ModelData, RenderTextureData, TextureImport,
};
use umbara_render::{Renderer, Target, wgpu};
use umbara_runtime::frame::{self, FrameInput, FrameState};
use umbara_scene::Scene;
use umbara_scene::components::{Light, LightKind, MeshRenderer, ShadowType, Transform};
use umbara_scene::settings::{GraphicsSettings, Upscaler};

struct NoAssets;

impl AssetSource for NoAssets {
    fn load_model(&self, g: &str) -> Result<ModelData, String> {
        Err(g.to_owned())
    }
    fn load_image(&self, g: &str) -> Result<ImageData, String> {
        Err(g.to_owned())
    }
    fn load_material(&self, g: &str) -> Result<MaterialData, String> {
        Err(g.to_owned())
    }
    fn texture_import(&self, _: &str) -> TextureImport {
        TextureImport::default()
    }
    fn load_render_texture(&self, g: &str) -> Result<RenderTextureData, String> {
        Err(g.to_owned())
    }
    fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
        Err(g.to_owned())
    }
    /// One profile: "no-aa": tonemapping, bloom and ambient occlusion (the camera's
    /// anti-aliasing is off).
    fn load_text(&self, g: &str) -> Result<String, String> {
        if g != "no-aa" {
            return Err(g.to_owned());
        }
        let mut p = umbara_scene::components::PostProfile::default();
        for e in ["tonemapping", "bloom", "ambient_occlusion"] {
            p.set_effect(e, true);
        }
        Ok(p.to_ron())
    }
}

const SIZE: [u32; 2] = [320, 180];

/// One GPU test at a time: devices made at once by tests running in parallel have hung the
/// driver now and then (every test waiting, none finishing). Held for the test's length.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GPU.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One device for every test here: making one per test took most of their time.
fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    static SHARED: std::sync::OnceLock<Option<(wgpu::Device, wgpu::Queue)>> =
        std::sync::OnceLock::new();
    SHARED
        .get_or_init(|| {
            let instance =
                wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
            pollster::block_on(adapter.request_device(&Default::default())).ok()
        })
        .clone()
}

/// The scene drawn for a few frames (temporal effects settle), as RGBA.
fn draw(scene: &Scene, graphics: &GraphicsSettings) -> Option<ImageData> {
    draw_with(scene, graphics, &NoAssets)
}

/// [`draw`], with the assets `src` has.
fn draw_with(
    scene: &Scene,
    graphics: &GraphicsSettings,
    src: &dyn AssetSource,
) -> Option<ImageData> {
    draw_for(scene, graphics, src, 8)
}

/// [`draw_with`], for `frames` frames.
fn draw_for(
    scene: &Scene,
    graphics: &GraphicsSettings,
    src: &dyn AssetSource,
    frames: u32,
) -> Option<ImageData> {
    let (device, queue) = gpu()?;
    let mut renderer = Renderer::new(&device, &queue);
    let mut target = Target::new(&device, SIZE);
    let mut state = FrameState::default();
    let mut cache = AssetCache::default();
    for _ in 0..frames {
        let input = FrameInput {
            size: SIZE,
            dt: 1.0 / 60.0,
        };
        let cams = frame::cameras(scene, src, &mut cache, &mut state, graphics, input, &|_| {
            false
        });
        frame::draw(&mut renderer, &mut target, &mut state, &cams);
    }
    renderer.read_pixels(&target)
}

/// Compares with `tests/golden/<name>.png`: on average within 3 levels of 255, and at most
/// 1 % of the pixels off by more than 40 (an edge a pixel aside).
fn check(name: &str, img: &ImageData) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.png"));
    if std::env::var("UMBARA_GOLDEN").is_ok_and(|v| v == "update") || !path.exists() {
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
        let png = umbara_assets::pak::encode_png(img).unwrap_or_default();
        let _ = std::fs::write(&path, png);
        return;
    }
    let Ok(bytes) = std::fs::read(&path) else {
        unreachable!("{} can be read", path.display());
    };
    let Ok(golden) = umbara_assets::pak::decode_image(&bytes) else {
        unreachable!("{} is an image", path.display());
    };
    assert_eq!(
        (golden.width, golden.height),
        (img.width, img.height),
        "{name}: size"
    );
    let mut total = 0u64;
    let mut far = 0usize;
    for (a, b) in img.rgba.chunks(4).zip(golden.rgba.chunks(4)) {
        let d = (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap_or(0);
        total += u64::from(d);
        if d > 40 {
            far += 1;
        }
    }
    let pixels = (img.width * img.height) as usize;
    let mean = total as f64 / pixels as f64;
    if mean > 3.0 || far * 100 > pixels {
        let out = path.with_file_name(format!("{name}.actual.png"));
        let _ = std::fs::write(
            &out,
            umbara_assets::pak::encode_png(img).unwrap_or_default(),
        );
        assert!(
            mean <= 3.0 && far * 100 <= pixels,
            "{name} differs from its golden image: mean {mean:.2}, {far} pixels far off (written to {})",
            out.display()
        );
    }
}

#[test]
fn the_default_scene_looks_as_it_did() {
    let _gpu = gpu_lock();
    let scene = Scene::default_3d("golden");
    let Some(img) = draw(&scene, &GraphicsSettings::default()) else {
        return;
    };
    check("default_scene", &img);
}

/// Point and spot lights with soft and PCSS shadows, DittoSR at half resolution with TAA off.
#[test]
fn lights_and_upscaling_look_as_they_did() {
    let _gpu = gpu_lock();
    let mut scene = Scene::default_3d("golden");
    let point = scene.spawn("Point", None);
    scene.set_transform(
        point,
        Transform::from_position(glam::Vec3::new(1.5, 1.5, 1.0)),
    );
    scene.insert(
        point,
        Light {
            kind: LightKind::Point,
            intensity: 4.0,
            range: 8.0,
            ..Default::default()
        },
    );
    let spot = scene.spawn("Spot", None);
    scene.set_transform(
        spot,
        Transform::from_position(glam::Vec3::new(-2.0, 3.0, 1.0)).looking_at(glam::Vec3::ZERO),
    );
    scene.insert(
        spot,
        Light {
            kind: LightKind::Spot,
            intensity: 6.0,
            range: 12.0,
            shadows: ShadowType::Pcss,
            light_size: 0.5,
            ..Default::default()
        },
    );
    let ball = scene.spawn("Ball", None);
    scene.set_transform(
        ball,
        Transform::from_position(glam::Vec3::new(-1.2, 0.5, 0.8)),
    );
    scene.insert(ball, MeshRenderer::with_mesh("builtin:sphere"));
    let graphics = GraphicsSettings {
        render_scale: 0.5,
        upscaler: Upscaler::DittoSr,
        post_profile: umbara_scene::components::PostProfileRef::new("no-aa"),
        ..Default::default()
    };
    // DittoSR smooths edges itself: no anti-aliasing on top.
    if let Some(cam) = scene.main_camera() {
        let mut c: umbara_scene::components::Camera = scene.get(cam).unwrap_or_default();
        c.anti_aliasing = umbara_scene::settings::AntiAliasing::None;
        scene.insert(cam, c);
    }
    let Some(img) = draw(&scene, &graphics) else {
        return;
    };
    check("lights_dittosr", &img);
}

/// Rails far off, thinner than a pixel and nearly level, with the camera turning slowly (about
/// 0.8 of a pixel a frame): what makes a temporal upscaler's far edges shimmer, a thin line
/// broken into dashes crawling along it. Each frame's mean distance from the mean of the frames
/// either side, in luma steps (0 to 255), over the last frames of `frames`.
fn rails_shimmer(
    graphics: &GraphicsSettings,
    aa: umbara_scene::settings::AntiAliasing,
) -> Option<f64> {
    let (device, queue) = gpu()?;
    let mut scene = Scene::default_3d("Rails");
    for e in scene.roots().to_vec() {
        if scene.name(e) == "Cube" {
            scene.set_transform(e, Transform::from_position(glam::Vec3::new(0.0, -5.0, 0.0)));
        }
    }
    for i in 0..6 {
        let rail = scene.spawn(&format!("Rail {i}"), None);
        let mut t = Transform::from_position(glam::Vec3::new(
            0.0,
            4.0 + 1.6 * i as f32,
            -14.0 - 3.0 * i as f32,
        ));
        t.rotation = glam::Quat::from_rotation_z(0.03 + 0.01 * i as f32);
        t.scale = glam::Vec3::new(60.0, 0.05, 0.05);
        scene.set_transform(rail, t);
        scene.insert(rail, MeshRenderer::with_mesh("builtin:cube"));
    }
    let cam = scene.main_camera()?;
    let mut c: umbara_scene::components::Camera = scene.get(cam).unwrap_or_default();
    c.anti_aliasing = aa;
    scene.insert(cam, c);
    let mut renderer = Renderer::new(&device, &queue);
    let mut target = Target::new(&device, SIZE);
    let mut state = FrameState::default();
    let mut cache = AssetCache::default();
    let mut lumas: Vec<Vec<f32>> = Vec::new();
    let (frames, kept) = (48, 24);
    for n in 0..frames {
        let yaw = 0.0025 * n as f32;
        let mut t = Transform::from_position(glam::Vec3::new(0.0, 1.2, 4.0));
        t.rotation = glam::Quat::from_rotation_y(-0.1 + yaw) * glam::Quat::from_rotation_x(0.25);
        scene.set_transform(cam, t);
        let input = FrameInput {
            size: SIZE,
            dt: 1.0 / 60.0,
        };
        let cams = frame::cameras(
            &scene,
            &NoAssets,
            &mut cache,
            &mut state,
            graphics,
            input,
            &|_| false,
        );
        frame::draw(&mut renderer, &mut target, &mut state, &cams);
        if n >= frames - kept {
            let img = renderer.read_pixels(&target)?;
            let luma = img
                .rgba
                .chunks(4)
                .map(|p| {
                    0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
                })
                .collect();
            lumas.push(luma);
        }
    }
    let mut sum = 0.0f64;
    let mut count = 0usize;
    // The band of sky the rails cross.
    let w = SIZE[0] as usize;
    let band = w * SIZE[1] as usize / 3..w * SIZE[1] as usize * 2 / 3;
    for f in lumas.windows(3) {
        for i in band.clone() {
            sum += f64::from((f[1][i] - 0.5 * (f[0][i] + f[2][i])).abs());
            count += 1;
        }
    }
    Some(sum / count.max(1) as f64)
}

/// DittoSR keeps thin far lines steadier than the native image with temporal anti-aliasing
/// does while the view moves slowly: the lock on lines one sample thin holds in motion.
#[test]
fn thin_lines_hold_steady_in_slow_motion() {
    use umbara_scene::settings::AntiAliasing;
    let _gpu = gpu_lock();
    let ditto = |scale: f32| GraphicsSettings {
        render_scale: scale,
        upscaler: Upscaler::DittoSr,
        ..Default::default()
    };
    let Some(native) = rails_shimmer(&GraphicsSettings::default(), AntiAliasing::None) else {
        return;
    };
    let taa = rails_shimmer(&GraphicsSettings::default(), AntiAliasing::Taa).unwrap_or(0.0);
    let d67 = rails_shimmer(&ditto(0.67), AntiAliasing::Taa).unwrap_or(0.0);
    let d50 = rails_shimmer(&ditto(0.5), AntiAliasing::Taa).unwrap_or(0.0);
    // Before the lock held in motion, DittoSR shimmered here as much as the native image with
    // temporal anti-aliasing (0.27 against 0.26 at 67 %), now a quarter less (0.20).
    println!("rails shimmer: native {native:.3} taa {taa:.3} dittosr 67% {d67:.3} 50% {d50:.3}");
    assert!(
        taa < native * 0.5,
        "TAA steadies the rails: {taa} against {native}"
    );
    for (scale, d) in [(67, d67), (50, d50)] {
        assert!(
            d < taa * 0.9,
            "DittoSR at {scale} %: {d} against TAA's {taa}"
        );
    }
}

/// Frame generation with the camera orbiting a cube ringed by thin posts (fast, as a stick
/// turns it: everything moves, the posts across what's behind them): each frame made between
/// two against the frame drawn at its moment, by a renderer of its own. Half the error (3 dB)
/// of blending the two frames, and of showing the frame before again (29.9 dB against 26.0
/// and 24.1 when written); the last is kept as a golden image.
#[test]
fn generated_frames_follow_an_orbiting_camera() {
    let _gpu = gpu_lock();
    let Some([g, b, h]) = orbit_generated(2, Some("framegen_orbit")) else {
        return;
    };
    assert!(g > b + 3.0, "generated {g:.2} dB against blending's {b:.2}");
    assert!(g > h + 3.0, "generated {g:.2} dB against holding's {h:.2}");
}

/// 3x and 4x: two and three frames made between each two drawn, at their own moments (a
/// third and two thirds of the way...), each better than blending the two frames by as much
/// or showing the first again. The posts move further between frames drawn (three and four
/// steps of the orbit), so it's harder than 2x: 28.9 dB against 24.4 and 22.4 for 3x, 27.3
/// against 23.1 and 21.2 for 4x, when written.
#[test]
fn several_frames_are_generated_between_two() {
    let _gpu = gpu_lock();
    for m in [3, 4] {
        let Some([g, b, h]) = orbit_generated(m, None) else {
            return;
        };
        assert!(
            g > b + 3.0,
            "{m}x: generated {g:.2} dB against blending's {b:.2}"
        );
        assert!(
            g > h + 3.0,
            "{m}x: generated {g:.2} dB against holding's {h:.2}"
        );
    }
}

/// The orbit of [`generated_frames_follow_an_orbiting_camera`] at `multiplier` times the
/// frames drawn: the PSNR (dB) of the frames made, of blending the two frames by the same
/// share, and of showing the first again, against those drawn at their moments; the last made
/// kept as the golden image `golden`, if given. None without a GPU.
fn orbit_generated(multiplier: u32, golden: Option<&str>) -> Option<[f64; 3]> {
    use umbara_scene::settings::AntiAliasing;
    let (device, queue) = gpu()?;
    let mut scene = Scene::default_3d("Orbit");
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let post = scene.spawn(&format!("Post {i}"), None);
        let mut t = Transform::from_position(glam::Vec3::new(2.2 * a.sin(), 1.0, 2.2 * a.cos()));
        t.scale = glam::Vec3::new(0.15, 2.0, 0.15);
        scene.set_transform(post, t);
        scene.insert(post, MeshRenderer::with_mesh("builtin:cube"));
    }
    let cam = scene.main_camera()?;
    let mut c: umbara_scene::components::Camera = scene.get(cam).unwrap_or_default();
    c.anti_aliasing = AntiAliasing::None;
    scene.insert(cam, c);
    let graphics = GraphicsSettings::default();
    // The frames made between (every `multiplier`th, with frame generation) and those drawn
    // between.
    let mut made = (
        Renderer::new(&device, &queue),
        Target::new(&device, SIZE),
        FrameState::default(),
        AssetCache::default(),
    );
    let mut drawn = (
        Renderer::new(&device, &queue),
        Target::new(&device, SIZE),
        FrameState::default(),
        AssetCache::default(),
    );
    // Squared errors summed: generated, blend, hold.
    let mut sums = [0.0f64; 3];
    let mut measured = 0u32;
    let mut kept: Option<ImageData> = None;
    let mut before: Option<ImageData> = None;
    // The frames drawn since the last made from (at 1/m, 2/m... of the way).
    let mut truths: Vec<ImageData> = Vec::new();
    let m = multiplier;
    for n in 0..12 * m {
        // 0.05 radians a frame: 170 degrees a second at 60.
        let yaw = 0.05 * n as f32;
        let mut t =
            Transform::from_position(glam::Vec3::new(5.0 * yaw.sin(), 1.2, 5.0 * yaw.cos()));
        t.rotation = glam::Quat::from_rotation_y(yaw) * glam::Quat::from_rotation_x(-0.12);
        scene.set_transform(cam, t);
        let input = FrameInput {
            size: SIZE,
            dt: 1.0 / 60.0,
        };
        let from = n % m == 0;
        let (renderer, target, state, cache) = if from { &mut made } else { &mut drawn };
        let cams = frame::cameras(&scene, &NoAssets, cache, state, &graphics, input, &|_| {
            false
        });
        frame::draw(renderer, target, state, &cams);
        if !from {
            truths.extend(renderer.read_pixels(target));
            continue;
        }
        let generated = renderer.generate_frames(target, m);
        let after = renderer.read_pixels(target);
        if generated == (m - 1) as usize
            && n >= 4 * m
            && truths.len() == generated
            && let (Some(b), Some(a)) = (&before, &after)
        {
            for (i, truth) in truths.iter().enumerate() {
                let Some(img) = renderer.read_generated(target, i) else {
                    continue;
                };
                let share = (i + 1) as f64 / f64::from(m);
                for k in (0..img.rgba.len()).filter(|k| k % 4 != 3) {
                    let t = f64::from(truth.rgba[k]);
                    let blend = (1.0 - share) * f64::from(b.rgba[k]) + share * f64::from(a.rgba[k]);
                    for (s, v) in
                        sums.iter_mut()
                            .zip([f64::from(img.rgba[k]), blend, f64::from(b.rgba[k])])
                    {
                        *s += (v - t) * (v - t);
                    }
                }
                measured += 1;
                kept = Some(img);
            }
        }
        truths.clear();
        before = after;
    }
    let Some(kept) = kept else {
        unreachable!("frames were generated");
    };
    let samples = f64::from(measured * SIZE[0] * SIZE[1] * 3);
    let psnr = sums.map(|s| 10.0 * (255.0 * 255.0 / (s / samples).max(1e-9)).log10());
    println!(
        "{m}x generated frames: psnr {:.2} dB, blend {:.2}, hold {:.2}",
        psnr[0], psnr[1], psnr[2]
    );
    if let Some(name) = golden {
        check(name, &kept);
    }
    Some(psnr)
}

/// A tall pole in the sun, its shadow filtered with `shadows` and the sun `size` degrees wide.
fn pole(shadows: ShadowType, size: f32) -> Scene {
    let mut scene = Scene::default_3d("Pole");
    for e in scene.roots().to_vec() {
        match scene.name(e).as_str() {
            "Directional Light" => {
                let mut l: Light = scene.get(e).unwrap_or_default();
                l.shadows = shadows;
                l.light_size = size;
                scene.insert(e, l);
            }
            "Cube" => {
                let mut t = Transform::from_position(glam::Vec3::new(0.0, 1.5, 0.0));
                t.scale = glam::Vec3::new(0.3, 3.0, 0.3);
                scene.set_transform(e, t);
            }
            "Main Camera" => scene.set_transform(
                e,
                Transform::from_position(glam::Vec3::new(1.0, 4.0, 1.5))
                    .looking_at(glam::Vec3::new(0.8, 0.0, -1.3)),
            ),
            _ => {}
        }
    }
    scene
}

/// How much two pictures of the same scene differ (the sum of their pixels' differences).
fn difference(a: &ImageData, b: &ImageData) -> u64 {
    a.rgba
        .iter()
        .zip(&b.rgba)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum()
}

/// PCSS blurs a shadow more the further it falls from its caster (a pole's tip, metres from
/// the ground), well past Soft's even blur; with a tiny light it's as soft as Soft, not harder.
#[test]
fn pcss_softens_shadows_away_from_their_caster() {
    let _gpu = gpu_lock();
    let g = GraphicsSettings::default();
    let Some(hard) = draw(&pole(ShadowType::Hard, 1.5), &g) else {
        return;
    };
    let Some(soft) = draw(&pole(ShadowType::Soft, 1.5), &g) else {
        return;
    };
    let Some(pcss) = draw(&pole(ShadowType::Pcss, 1.5), &g) else {
        return;
    };
    let Some(tiny) = draw(&pole(ShadowType::Pcss, 0.0), &g) else {
        return;
    };
    // How far each is from hard edges.
    let (soft, pcss, tiny) = (
        difference(&soft, &hard),
        difference(&pcss, &hard),
        difference(&tiny, &hard),
    );
    assert!(pcss > soft * 2, "PCSS {pcss} vs Soft {soft}");
    assert!(tiny * 10 >= soft * 8, "a tiny light: {tiny} vs Soft {soft}");
}

/// A screenshot: the scene through its camera at twice the size, its interface on top.
#[test]
fn screenshots_show_the_game_and_its_interface() {
    let _gpu = gpu_lock();
    use umbara_scene::components::{Canvas, UiImage, UiRect};
    let Some((device, queue)) = gpu() else {
        return;
    };
    let mut scene = Scene::default_3d("Shot");
    let canvas = scene.spawn("Canvas", None);
    scene.insert(canvas, Canvas::default());
    let panel = scene.spawn("Panel", Some(canvas));
    // The top left quarter of the screen.
    scene.insert(
        panel,
        UiRect {
            anchor_min: glam::Vec2::ZERO,
            anchor_max: glam::Vec2::splat(0.5),
            size: glam::Vec2::ZERO,
            ..Default::default()
        },
    );
    scene.insert(
        panel,
        UiImage {
            color: umbara_scene::components::Rgba::rgb(1.0, 0.0, 0.0),
            ..Default::default()
        },
    );
    let mut renderer = Renderer::new(&device, &queue);
    let mut cache = AssetCache::default();
    let size = umbara_runtime::capture::scaled(SIZE, 2.0, 8192);
    let img = umbara_runtime::capture::capture(
        &mut renderer,
        &device,
        &queue,
        &scene,
        &NoAssets,
        &mut cache,
        &GraphicsSettings::default(),
        size,
    );
    let Some(img) = img else {
        unreachable!("read back");
    };
    assert_eq!([img.width, img.height], [640, 360]);
    let px = |x: u32, y: u32| {
        let i = ((y * img.width + x) * 4) as usize;
        [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
    };
    assert_eq!(px(40, 40), [255, 0, 0], "the interface");
    let sky = px(600, 20);
    assert!(sky[2] > sky[0], "the scene's sky behind: {sky:?}");
}

/// A screenshot of a scene with realtime global illumination shows its light: the renderer
/// builds the scene's hierarchy for rays in its first frame (not on another thread, which
/// a big scene's takes longer than a capture's frames), and the capture draws enough frames
/// for the bounces to settle, as the game shows them after a while.
#[test]
fn screenshots_show_realtime_gi() {
    let _gpu = gpu_lock();
    let Some((device, queue)) = gpu() else {
        return;
    };
    let g = GraphicsSettings::default();
    let scene = |on: bool| {
        let mut scene = Scene::default_3d("GI");
        scene.settings.realtime_gi.enabled = on;
        scene.settings.realtime_gi.intensity = 4.0;
        scene
    };
    // One frame, its hierarchy built at once or on another thread.
    let first = |on: bool, at_once: bool| {
        let mut renderer = Renderer::new(&device, &queue);
        renderer.build_rays_at_once(at_once);
        let mut target = Target::new(&device, SIZE);
        let mut state = FrameState::default();
        let mut cache = AssetCache::default();
        let input = FrameInput {
            size: SIZE,
            dt: 1.0 / 60.0,
        };
        let cams = frame::cameras(
            &scene(on),
            &NoAssets,
            &mut cache,
            &mut state,
            &g,
            input,
            &|_| false,
        );
        frame::draw(&mut renderer, &mut target, &mut state, &cams);
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("read back");
        };
        img
    };
    let off = first(false, false);
    let threaded = difference(&first(true, false), &off);
    let at_once = difference(&first(true, true), &off);
    assert!(
        at_once > 100_000 && threaded * 10 < at_once,
        "the first frame's bounce: built at once {at_once}, on another thread {threaded}"
    );
    let shoot = |on: bool| {
        let mut renderer = Renderer::new(&device, &queue);
        let mut cache = AssetCache::default();
        let shot = umbara_runtime::capture::capture(
            &mut renderer,
            &device,
            &queue,
            &scene(on),
            &NoAssets,
            &mut cache,
            &g,
            SIZE,
        );
        let Some(shot) = shot else {
            unreachable!("read back");
        };
        shot
    };
    let Some(settled) = draw_for(&scene(true), &g, &NoAssets, 240) else {
        return;
    };
    let lit = difference(&settled, &shoot(false));
    let shot = difference(&settled, &shoot(true));
    assert!(
        shot * 20 < lit,
        "the shot {shot} from the settled light, without it {lit}"
    );
}

/// Light probes baked with more bounces are brighter in a closed room of pale walls: each
/// bounce after the first bakes them again, the walls lit by the probes' light before.
#[test]
fn light_probe_bounces_brighten_a_closed_room() {
    let _gpu = gpu_lock();
    use umbara_scene::components::LightProbeGroup;
    let Some((device, queue)) = gpu() else {
        return;
    };
    let bake = |bounces: u32| -> f32 {
        let mut scene = Scene::default_3d("Room");
        for e in scene.roots().to_vec() {
            if matches!(
                scene.name(e).as_str(),
                "Cube" | "Ground" | "Directional Light"
            ) {
                scene.despawn(e);
            }
        }
        scene.settings.lighting.ambient_intensity = 0.0;
        scene.settings.light_probes.bounces = bounces;
        // Six walls round the origin, 4 m apart.
        let walls = [
            (
                glam::Vec3::new(0.0, -2.1, 0.0),
                glam::Vec3::new(4.4, 0.2, 4.4),
            ),
            (
                glam::Vec3::new(0.0, 2.1, 0.0),
                glam::Vec3::new(4.4, 0.2, 4.4),
            ),
            (
                glam::Vec3::new(-2.1, 0.0, 0.0),
                glam::Vec3::new(0.2, 4.4, 4.4),
            ),
            (
                glam::Vec3::new(2.1, 0.0, 0.0),
                glam::Vec3::new(0.2, 4.4, 4.4),
            ),
            (
                glam::Vec3::new(0.0, 0.0, -2.1),
                glam::Vec3::new(4.4, 4.4, 0.2),
            ),
            (
                glam::Vec3::new(0.0, 0.0, 2.1),
                glam::Vec3::new(4.4, 4.4, 0.2),
            ),
        ];
        for (at, size) in walls {
            let wall = scene.spawn("Wall", None);
            let mut t = Transform::from_position(at);
            t.scale = size;
            scene.set_transform(wall, t);
            scene.insert(wall, MeshRenderer::with_mesh("builtin:cube"));
        }
        let lamp = scene.spawn("Lamp", None);
        scene.set_transform(
            lamp,
            Transform::from_position(glam::Vec3::new(0.0, 1.0, 0.0)),
        );
        scene.insert(
            lamp,
            Light {
                kind: LightKind::Point,
                intensity: 4.0,
                range: 10.0,
                ..Default::default()
            },
        );
        let group = scene.spawn("Probes", None);
        scene.insert(
            group,
            // Over the walls (what's inside takes the bounce), a probe in the middle.
            LightProbeGroup {
                size: glam::Vec3::splat(4.4),
                spacing: 2.2,
                ..Default::default()
            },
        );
        let mut renderer = Renderer::new(&device, &queue);
        let mut cache = AssetCache::default();
        let (template, mut items) =
            frame::bake_view(&scene, &NoAssets, &mut cache, &GraphicsSettings::default());
        let baked = frame::bake_light_probes(
            &mut scene,
            &[group],
            &template,
            &mut items,
            &mut |view, items, at| renderer.bake_light_probe(view, items, at),
        );
        assert_eq!(baked, Ok(27), "3 × 3 × 3 probes");
        assert!(
            items.iter().all(|it| it.light.is_none()),
            "the items as given"
        );
        let g: LightProbeGroup = scene.get(group).unwrap_or_default();
        assert!(g.is_baked());
        // The middle one's light's constant term, red, green and blue.
        let middle = 13 * umbara_scene::components::PROBE_SH;
        g.baked
            .get(middle..middle + 3)
            .map_or(0.0, |rgb| rgb.iter().sum())
    };
    let one = bake(1);
    let three = bake(3);
    assert!(
        one > 0.0 && three > one * 1.3,
        "one bounce {one}, three {three}"
    );
}

/// A source whose one font, "mono", is a monospaced one (the editor's code font).
struct MonoFont;

impl AssetSource for MonoFont {
    fn load_model(&self, g: &str) -> Result<ModelData, String> {
        NoAssets.load_model(g)
    }
    fn load_image(&self, g: &str) -> Result<ImageData, String> {
        NoAssets.load_image(g)
    }
    fn load_material(&self, g: &str) -> Result<MaterialData, String> {
        NoAssets.load_material(g)
    }
    fn texture_import(&self, g: &str) -> TextureImport {
        NoAssets.texture_import(g)
    }
    fn load_render_texture(&self, g: &str) -> Result<RenderTextureData, String> {
        NoAssets.load_render_texture(g)
    }
    fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
        NoAssets.load_probe(g)
    }
    fn load_text(&self, g: &str) -> Result<String, String> {
        NoAssets.load_text(g)
    }
    fn load_font(&self, g: &str) -> Result<Vec<u8>, String> {
        if g != "mono" {
            return Err(g.to_owned());
        }
        Ok(include_bytes!("../../umbara_editor/assets/fonts/JetBrainsMono-Regular.ttf").to_vec())
    }
}

/// A screenshot draws text in its own font, though the shot is its first frame (egui takes
/// a new font between frames).
#[test]
fn screenshots_draw_text_in_its_own_font() {
    let _gpu = gpu_lock();
    use umbara_scene::components::{Canvas, FontRef, UiRect, UiText};
    let Some((device, queue)) = gpu() else {
        return;
    };
    let shoot = |font: &str| {
        let mut scene = Scene::default_3d("Shot");
        let canvas = scene.spawn("Canvas", None);
        scene.insert(canvas, Canvas::default());
        let label = scene.spawn("Label", Some(canvas));
        scene.insert(
            label,
            UiRect {
                anchor_min: glam::Vec2::ZERO,
                anchor_max: glam::Vec2::ONE,
                size: glam::Vec2::ZERO,
                ..Default::default()
            },
        );
        scene.insert(
            label,
            UiText {
                text: "Illiterate 1111".into(),
                font: FontRef::new(font),
                font_size: 40.0,
                color: umbara_scene::components::Rgba::WHITE,
                ..Default::default()
            },
        );
        let mut renderer = Renderer::new(&device, &queue);
        let mut cache = AssetCache::default();
        let img = umbara_runtime::capture::capture(
            &mut renderer,
            &device,
            &queue,
            &scene,
            &MonoFont,
            &mut cache,
            &GraphicsSettings::default(),
            SIZE,
        );
        let Some(img) = img else {
            unreachable!("read back");
        };
        img.rgba
    };
    let own = shoot("mono");
    let engines = shoot("");
    let differ = own
        .chunks(4)
        .zip(engines.chunks(4))
        .filter(|(a, b)| a[0].abs_diff(b[0]) > 40)
        .count();
    assert!(
        differ > 60,
        "the same text in both fonts: {differ} pixels differ"
    );
}

/// A line drawn across the view and a trail left behind: bright where they are, the scene
/// as it was elsewhere.
#[test]
fn lines_and_trails_are_drawn_where_they_go() {
    let _gpu = gpu_lock();
    use umbara_scene::curves::{Curve, Gradient};
    use umbara_scene::lines::{LineRenderer, TrailPoints, TrailRenderer};
    let g = GraphicsSettings::default();
    let plain = Scene::default_3d("t");
    let mut scene = Scene::default_3d("t");
    let Some(cam) = scene.find("Main Camera") else {
        unreachable!("a camera");
    };
    let m = scene.global_matrix(cam);
    let (eye, fwd) = (
        m.transform_point3(glam::Vec3::ZERO),
        m.transform_vector3(glam::Vec3::NEG_Z),
    );
    let right = m.transform_vector3(glam::Vec3::X);
    let mid = eye + fwd.normalize() * 3.0;
    let line = scene.spawn("Laser", None);
    scene.insert(
        line,
        LineRenderer {
            points: vec![mid - right * 2.0, mid + right * 2.0],
            world_space: true,
            width: 0.3,
            width_curve: Curve::linear(1.0, 1.0),
            color: Gradient::between(
                umbara_scene::components::Color::rgb(1.0, 0.0, 0.0),
                umbara_scene::components::Color::rgb(1.0, 0.0, 0.0),
            ),
            ..Default::default()
        },
    );
    let comet = scene.spawn("Comet", None);
    scene.insert(comet, TrailRenderer::default());
    scene.insert(
        comet,
        TrailPoints {
            points: vec![(mid + fwd * 0.0 - glam::Vec3::Y * 0.8, 0.0)],
        },
    );
    let Some(a) = draw(&plain, &g) else {
        return;
    };
    let Some(b) = draw(&scene, &g) else {
        return;
    };
    let at = |img: &ImageData, x: u32, y: u32| {
        let i = ((y * img.width + x) * 4) as usize;
        [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
    };
    let c = at(&b, SIZE[0] / 2, SIZE[1] / 2);
    assert!(
        c[0] > 150 && c[1] < 80 && c[2] < 80,
        "red across the middle: {c:?}"
    );
    assert_eq!(at(&a, 4, 4), at(&b, 4, 4), "the rest as it was");
}

/// Two materials with the same values, one on Standard, one on Standard's graph (and the
/// same for Unlit): the graph's shader.
struct GraphMaterials;

impl AssetSource for GraphMaterials {
    fn load_model(&self, g: &str) -> Result<ModelData, String> {
        Err(g.to_owned())
    }
    fn load_image(&self, g: &str) -> Result<ImageData, String> {
        Err(g.to_owned())
    }
    fn load_material(&self, g: &str) -> Result<MaterialData, String> {
        use umbara_assets::shader::PropertyValue as V;
        let (shader, lit) = match g {
            "standard" => (umbara_assets::shader::STANDARD, true),
            "standard-graph" => ("standard.ushadergraph", true),
            "unlit" => (umbara_assets::shader::UNLIT, false),
            "unlit-graph" => ("unlit.ushadergraph", false),
            _ => return Err(g.to_owned()),
        };
        let mut m = MaterialData {
            shader: shader.to_owned(),
            ..Default::default()
        };
        m.properties
            .insert("base_color".into(), V::Color([0.8, 0.35, 0.2, 1.0]));
        if lit {
            m.properties.insert("metallic".into(), V::Float(0.4));
            m.properties.insert("smoothness".into(), V::Float(0.75));
            m.properties
                .insert("emission".into(), V::Color([0.3, 0.15, 0.0, 1.0]));
            m.properties
                .insert("emission_intensity".into(), V::Float(2.0));
        }
        Ok(m)
    }
    fn texture_import(&self, _: &str) -> TextureImport {
        TextureImport::default()
    }
    fn load_render_texture(&self, g: &str) -> Result<RenderTextureData, String> {
        Err(g.to_owned())
    }
    fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
        Err(g.to_owned())
    }
    fn load_text(&self, g: &str) -> Result<String, String> {
        let graph = match g {
            "standard.ushadergraph" => umbara_assets::graph::ShaderGraph::standard(),
            "unlit.ushadergraph" => umbara_assets::graph::ShaderGraph::unlit(),
            _ => return Err(g.to_owned()),
        };
        graph.to_ron()
    }
}

/// Standard's and Unlit's graphs draw what Standard and Unlit draw, with a material's same
/// values: a lit, metallic, glowing sphere; a flat one.
#[test]
fn the_built_in_shaders_graphs_look_like_them() {
    let _gpu = gpu_lock();
    let scene = |material: &str| {
        let mut scene = Scene::default_3d("graph");
        let e = scene.spawn("Ball", None);
        scene.set_transform(e, Transform::from_position(glam::Vec3::new(0.0, 1.0, 0.0)));
        scene.insert(
            e,
            MeshRenderer {
                mesh: umbara_scene::components::MeshRef::new("builtin:sphere"),
                material: umbara_scene::components::MaterialRef::new(material),
                ..Default::default()
            },
        );
        scene
    };
    let g = GraphicsSettings::default();
    for (builtin, graph) in [("standard", "standard-graph"), ("unlit", "unlit-graph")] {
        let (Some(a), Some(b)) = (
            draw_with(&scene(builtin), &g, &GraphMaterials),
            draw_with(&scene(graph), &g, &GraphMaterials),
        ) else {
            return;
        };
        let mut total = 0u64;
        let mut far = 0usize;
        for (p, q) in a.rgba.chunks(4).zip(b.rgba.chunks(4)) {
            let d = (0..3).map(|i| p[i].abs_diff(q[i])).max().unwrap_or(0);
            total += u64::from(d);
            if d > 12 {
                far += 1;
            }
        }
        let pixels = (a.width * a.height) as usize;
        let mean = total as f64 / pixels as f64;
        // Not the magenta of a shader that doesn't compile, nor the sky alone.
        let centre = ((a.height / 2 * a.width + a.width / 2) * 4) as usize;
        let c = &b.rgba[centre..centre + 3];
        assert!(!(c[0] > 200 && c[1] < 60 && c[2] > 200), "{graph}: magenta");
        assert!(
            mean < 1.0 && far * 200 < pixels,
            "{graph} differs from {builtin}: mean {mean:.2}, {far} pixels far off"
        );
    }
}
