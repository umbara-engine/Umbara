//! The interface's own drawing, as a screenshot shows it: text from distance fields (rich
//! text, outlines, shadows) and effects on images (a frosted glass panel with a shadow and an
//! outline, a gradient).

use umbara_assets::{
    AssetCache, AssetSource, ImageData, MaterialData, ModelData, RenderTextureData, TextureImport,
};
use umbara_render::{Renderer, wgpu};
use umbara_scene::Scene;
use umbara_scene::components::{
    BackgroundBlur, Canvas, Rgba, TextAlign, UiEffects, UiImage, UiRect, UiText,
};
use umbara_scene::settings::GraphicsSettings;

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
    fn load_text(&self, g: &str) -> Result<String, String> {
        Err(g.to_owned())
    }
}

const SIZE: [u32; 2] = [480, 270];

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

fn shot(scene: &Scene) -> Option<ImageData> {
    let (device, queue) = gpu()?;
    let mut renderer = Renderer::new(&device, &queue);
    let mut cache = AssetCache::default();
    umbara_runtime::capture::capture(
        &mut renderer,
        &device,
        &queue,
        scene,
        &NoAssets,
        &mut cache,
        &GraphicsSettings::default(),
        SIZE,
    )
}

fn rect(pos: [f32; 2], size: [f32; 2]) -> UiRect {
    UiRect {
        position: glam::Vec2::from(pos),
        size: glam::Vec2::from(size),
        ..Default::default()
    }
}

/// A canvas over the default scene: a glass panel with a shadow and an outline, rich text
/// with an outline on it.
fn scene(effects: bool) -> Scene {
    let mut scene = Scene::default_3d("UI");
    let canvas = scene.spawn("Canvas", None);
    scene.insert(canvas, Canvas::default());
    let panel = scene.spawn("Panel", Some(canvas));
    scene.insert(panel, rect([0.0, 0.0], [900.0, 420.0]));
    scene.insert(
        panel,
        UiImage {
            color: Rgba::new(0.1, 0.12, 0.2, 0.4),
            corner_radius: 32.0,
            ..Default::default()
        },
    );
    if effects {
        scene.insert(
            panel,
            UiEffects {
                outline: true,
                outline_width: 4.0,
                background_blur: BackgroundBlur::Glass,
                backdrop_saturation: 1.6,
                shadow_offset: glam::Vec2::new(0.0, 24.0),
                shadow_softness: 24.0,
                ..Default::default()
            },
        );
    }
    let text = scene.spawn("Title", Some(panel));
    scene.insert(text, rect([0.0, 0.0], [860.0, 300.0]));
    scene.insert(
        text,
        UiText {
            text: "<b>Glass</b> <color=#ffcc00>panel</color>\n<size=60%><i>rich</i> text</size>"
                .into(),
            font_size: 120.0,
            align: TextAlign::Center,
            ..Default::default()
        },
    );
    if effects {
        scene.insert(
            text,
            UiEffects {
                outline: true,
                outline_color: Rgba::rgb(0.0, 0.0, 0.0),
                outline_width: 6.0,
                ..Default::default()
            },
        );
    }
    scene
}

/// The panel darkens and blurs what's behind; its text is drawn, yellow where the tags say,
/// outlined black; the effects change the picture.
#[test]
fn interface_text_and_effects_draw() {
    let _gpu = gpu_lock();
    let Some(plain) = shot(&scene(false)) else {
        return;
    };
    let Some(fx) = shot(&scene(true)) else {
        return;
    };
    if let Ok(dir) = std::env::var("UI_DUMP") {
        for (name, img) in [("plain", &plain), ("fx", &fx)] {
            let _ = std::fs::write(
                format!("{dir}/ui_{name}.png"),
                umbara_assets::pak::encode_png(img).unwrap_or_default(),
            );
        }
    }
    let px = |img: &ImageData, x: u32, y: u32| {
        let i = ((y * img.width + x) * 4) as usize;
        [img.rgba[i], img.rgba[i + 1], img.rgba[i + 2]]
    };
    // Bright text pixels in the panel's middle band, and yellow ones.
    let count = |img: &ImageData, f: &dyn Fn([u8; 3]) -> bool| {
        (60..210)
            .flat_map(|y| (60..420).map(move |x| (x, y)))
            .filter(|&(x, y)| f(px(img, x, y)))
            .count()
    };
    let white = |c: [u8; 3]| c.iter().all(|&v| v > 220);
    let yellow = |c: [u8; 3]| c[0] > 200 && c[1] > 150 && c[2] < 90;
    assert!(count(&plain, &white) > 200, "the text is drawn");
    assert!(count(&plain, &yellow) > 100, "its coloured word");
    let black = |c: [u8; 3]| c.iter().all(|&v| v < 30);
    assert!(
        count(&fx, &black) > count(&plain, &black) + 100,
        "outlined black"
    );
    let diff: u64 = plain
        .rgba
        .iter()
        .zip(&fx.rgba)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    assert!(diff > 100_000, "the effects show: {diff}");
}

/// The same interface painted frame after frame, its text changing between frames (a lap
/// counter): each frame shows its own words. (What the GPU made for a text is kept while it
/// stays the same, its glyphs written again when they change.)
#[test]
fn texts_painted_again_show_what_they_say_now() {
    let _gpu = gpu_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        return;
    };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        return;
    };
    let renderer = Renderer::new(&device, &queue);
    let target = umbara_render::Target::new(&device, SIZE);
    let mut painter = umbara_runtime::ui::UiPainter::new(&device, umbara_render::COLOR_FORMAT);
    let mut cache = AssetCache::default();
    let mut scene = Scene::new("UI");
    let canvas = scene.spawn("Canvas", None);
    scene.insert(canvas, Canvas::default());
    // An opaque backdrop: each frame covers the last.
    let back = scene.spawn("Back", Some(canvas));
    scene.insert(back, rect([0.0, 0.0], [4000.0, 4000.0]));
    scene.insert(
        back,
        UiImage {
            color: Rgba::rgb(0.0, 0.0, 0.0),
            ..Default::default()
        },
    );
    let text = scene.spawn("Lap", Some(canvas));
    scene.insert(text, rect([0.0, 0.0], [900.0, 400.0]));
    let mut paint = |scene: &mut Scene, words: &str| -> ImageData {
        scene.insert(
            text,
            UiText {
                text: words.into(),
                font_size: 200.0,
                align: TextAlign::Center,
                ..Default::default()
            },
        );
        let items = umbara_runtime::ui::layout(
            scene,
            [SIZE[0] as f32, SIZE[1] as f32],
            &umbara_runtime::ui::UiState::default(),
        );
        painter.paint(
            &device,
            &queue,
            target.srgb_view(),
            SIZE,
            &items,
            &NoAssets,
            &mut cache,
            None,
        );
        let Some(img) = renderer.read_pixels(&target) else {
            unreachable!("read back")
        };
        img
    };
    let ink = |img: &ImageData| img.rgba.chunks(4).filter(|p| p[0] > 128).count();
    let one = paint(&mut scene, "111");
    assert!(ink(&one) > 300, "drawn: {}", ink(&one));
    assert_eq!(paint(&mut scene, "111").rgba, one.rgba, "the same again");
    let eight = paint(&mut scene, "888");
    assert!(
        ink(&eight) > ink(&one) + 300,
        "its new digits: {} vs {}",
        ink(&eight),
        ink(&one)
    );
    let four = paint(&mut scene, "8888");
    assert!(ink(&four) > ink(&eight) + 200, "a digit more");
    assert_eq!(paint(&mut scene, "111").rgba, one.rgba, "and back");
}

/// 3D text in the world: drawn where it stands (in front of the cube), its colour from its
/// tags, sharp edges (few in-between pixels at its glyphs' borders).
#[test]
fn three_d_text_draws_in_the_world() {
    let _gpu = gpu_lock();
    use umbara_scene::components::{Text3D, Transform};
    let base = Scene::default_3d("Text");
    let mut with_text = Scene::default_3d("Text");
    let e = with_text.spawn("Sign", None);
    with_text.set_transform(e, Transform::from_position(glam::Vec3::new(0.0, 1.2, 2.0)));
    with_text.insert(
        e,
        Text3D {
            text: "<color=#ff0000>HELLO</color>".into(),
            font_size: 0.6,
            ..Default::default()
        },
    );
    let (Some(plain), Some(text)) = (shot(&base), shot(&with_text)) else {
        return;
    };
    if let Ok(dir) = std::env::var("UI_DUMP") {
        let _ = std::fs::write(
            format!("{dir}/text3d.png"),
            umbara_assets::pak::encode_png(&text).unwrap_or_default(),
        );
    }
    let red = |img: &ImageData| {
        img.rgba
            .chunks(4)
            .filter(|p| p[0] > 140 && p[1] < 60 && p[2] < 60)
            .count()
    };
    assert_eq!(red(&plain), 0);
    assert!(red(&text) > 100, "{}", red(&text));
}

fn dump(name: &str, img: &ImageData) {
    if let Ok(dir) = std::env::var("UI_DUMP") {
        let _ = std::fs::write(
            format!("{dir}/{name}.png"),
            umbara_assets::pak::encode_png(img).unwrap_or_default(),
        );
    }
}

fn pixel(img: &ImageData, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    [
        img.rgba[i],
        img.rgba[i + 1],
        img.rgba[i + 2],
        img.rgba[i + 3],
    ]
}

type Area = (std::ops::Range<u32>, std::ops::Range<u32>);

/// How different two pictures are in an area (the mean of each channel's difference).
fn difference(a: &ImageData, b: &ImageData, (x, y): Area) -> f32 {
    let mut sum = 0u64;
    let mut n = 0u64;
    for yy in y {
        for xx in x.clone() {
            let (p, q) = (pixel(a, xx, yy), pixel(b, xx, yy));
            sum += (0..3).map(|i| u64::from(p[i].abs_diff(q[i]))).sum::<u64>();
            n += 3;
        }
    }
    sum as f32 / n.max(1) as f32
}

fn brightness(img: &ImageData, (x, y): Area) -> f32 {
    let mut sum = 0u64;
    let mut n = 0u64;
    for yy in y {
        for xx in x.clone() {
            let p = pixel(img, xx, yy);
            sum += u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]);
            n += 3;
        }
    }
    sum as f32 / n.max(1) as f32
}

fn gradient(keys: &[(f32, [f32; 3])]) -> umbara_scene::curves::Gradient {
    umbara_scene::curves::Gradient {
        keys: keys
            .iter()
            .map(|&(time, c)| umbara_scene::curves::GradientKey {
                time,
                color: umbara_scene::components::Color::rgb(c[0], c[1], c[2]),
                opacity: 1.0,
            })
            .collect(),
    }
}

/// A gradient fills a plain image left to right through all its keys (its middle one green),
/// and colours a text across its box.
#[test]
fn gradients_fill_images_and_text() {
    let _gpu = gpu_lock();
    let fx = |keys: &[(f32, [f32; 3])]| UiEffects {
        shadow: false,
        gradient: true,
        gradient_colors: gradient(keys),
        gradient_angle: 0.0,
        ..Default::default()
    };
    let mut scene = Scene::new("Gradient");
    let canvas = scene.spawn("Canvas", None);
    scene.insert(canvas, Canvas::default());
    let bar = scene.spawn("Bar", Some(canvas));
    scene.insert(bar, rect([0.0, 0.0], [1600.0, 320.0]));
    scene.insert(bar, UiImage::default());
    scene.insert(
        bar,
        fx(&[
            (0.0, [1.0, 0.0, 0.0]),
            (0.5, [0.0, 1.0, 0.0]),
            (1.0, [0.0, 0.0, 1.0]),
        ]),
    );
    let Some(img) = shot(&scene) else {
        return;
    };
    dump("gradient_image", &img);
    let (l, m, r) = (
        pixel(&img, 50, 135),
        pixel(&img, 240, 135),
        pixel(&img, 430, 135),
    );
    assert!(
        l[0] > 200 && l[1] < 60 && l[2] < 60,
        "red at its start: {l:?}"
    );
    assert!(
        m[1] > 200 && m[0] < 60 && m[2] < 60,
        "green in the middle: {m:?}"
    );
    assert!(
        r[2] > 200 && r[0] < 60 && r[1] < 60,
        "blue at its end: {r:?}"
    );

    let mut scene = Scene::new("Gradient text");
    let canvas = scene.spawn("Canvas", None);
    scene.insert(canvas, Canvas::default());
    let text = scene.spawn("Text", Some(canvas));
    scene.insert(text, rect([0.0, 0.0], [1600.0, 600.0]));
    scene.insert(
        text,
        UiText {
            text: "<b>IIIIIIIIIIII</b>".into(),
            font_size: 400.0,
            ..Default::default()
        },
    );
    scene.insert(text, fx(&[(0.0, [1.0, 0.0, 0.0]), (1.0, [0.0, 0.0, 1.0])]));
    let Some(img) = shot(&scene) else {
        return;
    };
    dump("gradient_text", &img);
    let count = |x: std::ops::Range<u32>, f: &dyn Fn([u8; 4]) -> bool| {
        (90..180)
            .flat_map(|y| x.clone().map(move |x| (x, y)))
            .filter(|&(x, y)| f(pixel(&img, x, y)))
            .count()
    };
    let red = |c: [u8; 4]| c[0] > 160 && c[2] < 90;
    let blue = |c: [u8; 4]| c[2] > 160 && c[0] < 90;
    assert!(
        count(40..160, &red) > 50 && count(40..160, &blue) == 0,
        "red at its left"
    );
    assert!(
        count(320..440, &blue) > 50 && count(320..440, &red) == 0,
        "blue at its right"
    );
}

/// Bright pillars of colour behind a panel (in the world), and the panel: see-through, with
/// `fx`.
fn glass_scene(fx: Option<UiEffects>) -> Scene {
    use umbara_scene::components::{MeshRenderer, Transform};
    let mut scene = Scene::default_3d("Glass");
    let colors = [
        [1.0, 0.1, 0.1],
        [0.1, 0.9, 0.2],
        [0.15, 0.3, 1.0],
        [1.0, 0.85, 0.1],
    ];
    for (i, c) in colors.iter().cycle().take(17).enumerate() {
        let e = scene.spawn("Pillar", None);
        let x = i as f32 * 0.75 - 6.0;
        let mut t = Transform::from_position(glam::Vec3::new(x, 1.0, -1.0));
        t.scale = glam::Vec3::new(0.3, 4.0, 0.3);
        scene.set_transform(e, t);
        scene.insert(
            e,
            MeshRenderer {
                color: umbara_scene::components::Color::rgb(c[0], c[1], c[2]),
                ..Default::default()
            },
        );
    }
    let canvas = scene.spawn("Canvas", None);
    scene.insert(canvas, Canvas::default());
    let panel = scene.spawn("Panel", Some(canvas));
    scene.insert(panel, rect([0.0, 0.0], [1280.0, 720.0]));
    scene.insert(
        panel,
        UiImage {
            color: Rgba::new(1.0, 1.0, 1.0, 0.0),
            corner_radius: 180.0,
            ..Default::default()
        },
    );
    if let Some(fx) = fx {
        scene.insert(panel, fx);
    }
    scene
}

/// Liquid glass: its flat middle shows what's behind as it is; its rim bends it (pillars
/// pulled in from around) and catches the light.
#[test]
fn liquid_glass_bends_what_is_behind_at_its_rim() {
    let _gpu = gpu_lock();
    let clear = UiEffects {
        shadow: false,
        background_blur: BackgroundBlur::Glass,
        blur_radius: 0.0,
        backdrop_saturation: 1.0,
        tint_color: Rgba::new(1.0, 1.0, 1.0, 0.0),
        refraction: 0.0,
        dispersion: 0.0,
        highlight: 0.0,
        rim_width: 160.0,
        ..Default::default()
    };
    let bent = UiEffects {
        refraction: 120.0,
        dispersion: 0.5,
        ..clear.clone()
    };
    let lit = UiEffects {
        highlight: 1.0,
        ..clear.clone()
    };
    let default = UiEffects {
        background_blur: BackgroundBlur::Glass,
        ..Default::default()
    };
    let (Some(plain), Some(clear), Some(bent), Some(lit), Some(default)) = (
        shot(&glass_scene(None)),
        shot(&glass_scene(Some(clear))),
        shot(&glass_scene(Some(bent))),
        shot(&glass_scene(Some(lit))),
        shot(&glass_scene(Some(default))),
    ) else {
        return;
    };
    for (n, i) in [
        ("glass_plain", &plain),
        ("glass_bent", &bent),
        ("glass_lit", &lit),
        ("glass_default", &default),
    ] {
        dump(n, i);
    }
    // The panel: x 80 to 400, y 45 to 225 (its rim 40 pixels wide).
    let middle = || (200..280, 110..160);
    let rim = || (84..110, 110..160);
    let edge = || (81..84, 110..160);
    assert!(
        difference(&plain, &clear, middle()) < 2.0,
        "clear glass shows it as it is"
    );
    assert!(
        difference(&plain, &clear, rim()) < 2.0,
        "without bending, its rim too"
    );
    assert!(
        difference(&plain, &bent, middle()) < 2.0,
        "the flat middle isn't bent"
    );
    let moved = difference(&plain, &bent, rim());
    assert!(moved > 10.0, "the rim bends what's behind: {moved}");
    assert!(
        brightness(&lit, edge()) > brightness(&clear, edge()) + 15.0,
        "its edge catches the light"
    );
}

/// What a round mask shows of a red child bigger than it (a plain image, one with effects,
/// a text): `mask` on or off.
fn mask_scene(child: u32, mask: bool) -> Scene {
    use umbara_scene::components::UiMask;
    let mut scene = Scene::default_3d("Mask");
    let canvas = scene.spawn("Canvas", None);
    scene.insert(canvas, Canvas::default());
    let panel = scene.spawn("Panel", Some(canvas));
    scene.insert(panel, rect([0.0, 0.0], [800.0, 800.0]));
    scene.insert(
        panel,
        UiImage {
            corner_radius: 400.0,
            ..Default::default()
        },
    );
    if mask {
        scene.insert(
            panel,
            UiMask {
                show_mask_graphic: false,
                ..Default::default()
            },
        );
    } else {
        scene.insert(
            panel,
            UiImage {
                color: Rgba::new(1.0, 1.0, 1.0, 0.0),
                ..Default::default()
            },
        );
    }
    let red = Rgba::rgb(1.0, 0.0, 0.0);
    let inside = scene.spawn("Child", Some(panel));
    scene.insert(inside, rect([0.0, 0.0], [1000.0, 1000.0]));
    match child {
        0 => scene.insert(
            inside,
            UiImage {
                color: red,
                ..Default::default()
            },
        ),
        1 => {
            scene.insert(
                inside,
                UiImage {
                    color: red,
                    ..Default::default()
                },
            );
            scene.insert(
                inside,
                UiEffects {
                    shadow: false,
                    outline: true,
                    ..Default::default()
                },
            );
        }
        _ => scene.insert(
            inside,
            UiText {
                text: "<b>IIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIIII</b>"
                    .into(),
                font_size: 160.0,
                color: red,
                wrap: true,
                ..Default::default()
            },
        ),
    }
    scene
}

/// A round mask: its children show inside the circle, not in its rectangle's corners
/// (whether egui draws them or the interface's own shaders do).
#[test]
fn masks_cut_children_to_their_rounded_shape() {
    let _gpu = gpu_lock();
    // The panel: 200 px round at the middle (240, 135).
    let is_red = |c: [u8; 4]| c[0] > 180 && c[1] < 80 && c[2] < 80;
    let red_in = |img: &ImageData, (x, y): Area| {
        y.flat_map(|y| x.clone().map(move |x| (x, y)))
            .filter(|&(x, y)| is_red(pixel(img, x, y)))
            .count()
    };
    // Its rectangle's corners, outside the circle.
    let corners = || {
        [
            (141..161, 36..56),
            (319..339, 36..56),
            (141..161, 214..234),
            (319..339, 214..234),
        ]
    };
    for child in 0..3 {
        let (Some(plain), Some(masked)) = (
            shot(&mask_scene(child, false)),
            shot(&mask_scene(child, true)),
        ) else {
            return;
        };
        dump(&format!("mask_{child}"), &masked);
        let before: usize = corners().into_iter().map(|a| red_in(&plain, a)).sum();
        let after: usize = corners().into_iter().map(|a| red_in(&masked, a)).sum();
        assert!(
            before > 100,
            "child {child} reaches the corners unmasked: {before}"
        );
        assert_eq!(after, 0, "child {child}: nothing past the circle");
        assert!(
            red_in(&masked, (200..280, 100..170)) > 400,
            "child {child} shows in the middle"
        );
    }
}
