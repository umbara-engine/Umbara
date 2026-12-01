//! Frame times of a scene drawn through its cameras: CPU (building the frame, encoding it) and
//! the wait for the GPU, median and 90th percentile over the measured frames.
//!
//! `cargo run --release -p umbara_runtime --example bench_scene -- <project> <scene> [w h warmup frames]`
//!
//! `BENCH_PROFILE=1` adds where the CPU's time goes, by profile scope (averaged a frame).
//! `BENCH_STATIC=1` draws as a game playing does: with static batching.
//! `BENCH_NO_OCCLUSION=1` leaves the scene's baked occlusion culling out.
//! `BENCH_BVH=1` also builds the scene's ray-tracing hierarchy, timed.
//! `BENCH_GLOBAL=1` sets a shader global (`smoothness`), as a script's `Shader.set_global` does.
//!
//! A scene of `synthetic:N` (any project) is made instead of read: N cubes in a grid, in eight
//! colours, lit by the sun and four point lights casting shadows, with lines over them, seen
//! by a camera that turns a little each frame. The last frame's pixels are hashed: the same
//! hash before and after a change to the engine is the same picture.

use umbara_assets::{AssetCache, AssetDb};
use umbara_render::{Renderer, Target, wgpu};
use umbara_runtime::frame::{self, FrameInput, FrameState};
use umbara_scene::Scene;
use umbara_scene::settings::GraphicsSettings;

fn stats(mut v: Vec<f64>) -> String {
    v.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| {
        let i = (v.len().saturating_sub(1) as f64 * q).round() as usize;
        v.get(i).copied().unwrap_or(0.0)
    };
    format!("median {:6.2} ms  p90 {:6.2} ms", at(0.5), at(0.9))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [project, scene_path, ..] = args.as_slice() else {
        eprintln!("usage: bench_scene <project> <scene.uscene> [w h warmup frames]");
        std::process::exit(2);
    };
    let num = |i: usize, d: u32| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(d);
    let (w, h, warmup, frames) = (num(2, 1920), num(3, 1080), num(4, 30), num(5, 120));
    let root = std::path::Path::new(project);
    let (db, _) = AssetDb::open(root);
    let graphics = std::fs::read_to_string(root.join("umbara.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("graphics").cloned())
        .and_then(|g| g.try_into::<GraphicsSettings>().ok())
        .unwrap_or_default();
    let t0 = std::time::Instant::now();
    let synthetic = scene_path
        .strip_prefix("synthetic:")
        .and_then(|n| n.parse::<usize>().ok());
    let mut scene = match synthetic {
        Some(n) => synthetic_scene(n),
        None => {
            let text = std::fs::read_to_string(scene_path).unwrap_or_default();
            match Scene::from_ron("scene", &text) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{scene_path}: {e}");
                    std::process::exit(1);
                }
            }
        }
    };
    if std::env::var_os("BENCH_GLOBAL").is_some() {
        scene
            .shader_globals
            .insert("smoothness".into(), umbara_scene::ShaderValue::Number(0.6));
    }
    if std::env::var_os("BENCH_NO_OCCLUSION").is_some() {
        scene.settings.occlusion.data = Default::default();
    }
    println!(
        "scene: {} entities, read in {:.0} ms",
        scene.walk().len(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("no GPU");
        std::process::exit(1);
    };
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        eprintln!("no GPU device");
        std::process::exit(1);
    };
    let mut renderer = Renderer::new(&device, &queue);
    let mut target = Target::new(&device, [w, h]);
    let mut state = FrameState::default();
    state.set_static_batching(std::env::var_os("BENCH_STATIC").is_some());
    let mut cache = AssetCache::default();
    let (mut build, mut draw, mut wait, mut total) = (vec![], vec![], vec![], vec![]);
    let profiling = std::env::var_os("BENCH_PROFILE").is_some();
    umbara_assets::profile::set_recording(profiling);
    let mut scopes: Vec<(String, u8, f64)> = Vec::new();
    for i in 0..warmup + frames {
        if synthetic.is_some() {
            turn_camera(&mut scene, i);
        }
        let a = std::time::Instant::now();
        let input = FrameInput {
            size: target.size,
            dt: 1.0 / 60.0,
        };
        let cams = frame::cameras(
            &scene,
            &db,
            &mut cache,
            &mut state,
            &graphics,
            input,
            &|_| false,
        );
        let b = std::time::Instant::now();
        frame::draw(&mut renderer, &mut target, &mut state, &cams);
        let c = std::time::Instant::now();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let d = std::time::Instant::now();
        if let Some(f) = umbara_assets::profile::end_frame()
            && i >= warmup
        {
            for sc in &f.scopes {
                match scopes
                    .iter_mut()
                    .find(|(n, d, _)| n == sc.name && *d == sc.depth)
                {
                    Some(e) => e.2 += f64::from(sc.ms),
                    None => scopes.push((sc.name.to_owned(), sc.depth, f64::from(sc.ms))),
                }
            }
        }
        if i >= warmup {
            build.push((b - a).as_secs_f64() * 1000.0);
            draw.push((c - b).as_secs_f64() * 1000.0);
            wait.push((d - c).as_secs_f64() * 1000.0);
            total.push((d - a).as_secs_f64() * 1000.0);
        }
    }
    if let Some(img) = renderer.read_pixels(&target) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        img.rgba.hash(&mut h);
        println!("last frame's pixels: {:016x}", h.finish());
    }
    println!(
        "occlusion culling left out {} objects",
        state.occlusion_culled()
    );
    // `BENCH_BVH=1`: how long the scene's ray-tracing hierarchy takes to build.
    if std::env::var_os("BENCH_BVH").is_some() {
        let input = FrameInput {
            size: target.size,
            dt: 1.0 / 60.0,
        };
        let cams = frame::cameras(
            &scene,
            &db,
            &mut cache,
            &mut state,
            &graphics,
            input,
            &|_| false,
        );
        if let Some(c) = cams.first() {
            let t = std::time::Instant::now();
            let bvh = umbara_render::bvh::build(&c.items);
            println!(
                "ray-tracing hierarchy: {} triangles, {} nodes, built in {:.1} ms",
                bvh.triangles.len(),
                bvh.nodes.len(),
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    let (batches, batched) = state.static_batches();
    if batches > 0 {
        println!("static batches: {batches}, of {batched} entities");
    }
    println!("build frame (CPU): {}", stats(build));
    println!("encode (CPU):      {}", stats(draw));
    println!("wait for GPU:      {}", stats(wait));
    println!("total:             {}", stats(total));
    if profiling {
        scopes.sort_by(|a, b| b.2.total_cmp(&a.2));
        for (name, depth, ms) in scopes.iter().take(25) {
            println!(
                "  {:>7.2} ms  {}{name}",
                ms / f64::from(frames),
                "  ".repeat(*depth as usize)
            );
        }
    }
}

/// `n` cubes in a grid on a floor, in eight colours, a sun and four point lights casting
/// shadows, lines over the cubes and a camera.
fn synthetic_scene(n: usize) -> Scene {
    use glam::{Quat, Vec3};
    use umbara_scene::components::{
        Camera, Color, Light, LightKind, MeshRenderer, ShadowType, Transform,
    };
    use umbara_scene::lines::LineRenderer;
    let mut scene = Scene::new("synthetic");
    let side = (n as f32).sqrt().ceil() as usize;
    let half = side as f32;
    let floor = scene.spawn("Floor", None);
    scene.set_transform(
        floor,
        Transform {
            position: Vec3::new(0.0, -0.5, 0.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::new(half * 2.5, 0.1, half * 2.5),
        },
    );
    scene.insert(floor, MeshRenderer::default());
    let group = scene.spawn("Cubes", None);
    for i in 0..n {
        let (x, z) = ((i % side) as f32, (i / side) as f32);
        let e = scene.spawn("Cube", Some(group));
        let k = (i * 7 % 8) as f32 / 8.0;
        scene.set_transform(
            e,
            Transform {
                position: Vec3::new(x * 2.0 - half, ((i * 13) % 5) as f32 * 0.2, z * 2.0 - half),
                rotation: Quat::from_rotation_y(i as f32 * 0.37),
                scale: Vec3::splat(0.6 + (i % 3) as f32 * 0.2),
            },
        );
        scene.insert(
            e,
            MeshRenderer {
                color: Color::rgb(k, 1.0 - k, 0.5),
                ..MeshRenderer::with_mesh(if i % 4 == 0 {
                    "builtin:sphere"
                } else {
                    "builtin:cube"
                })
            },
        );
        if i % 500 == 0 {
            let l = scene.spawn("Line", Some(e));
            scene.insert(
                l,
                LineRenderer {
                    points: vec![Vec3::ZERO, Vec3::Y * 2.0, Vec3::new(1.0, 3.0, 0.0)],
                    width: 0.1,
                    ..Default::default()
                },
            );
        }
    }
    let sun = scene.spawn("Sun", None);
    scene.set_transform(
        sun,
        Transform::default().looking_at(Vec3::new(-0.4, -1.0, -0.3)),
    );
    scene.insert(sun, Light::default());
    for (i, p) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
        .into_iter()
        .enumerate()
    {
        let e = scene.spawn("Lamp", None);
        scene.set_transform(
            e,
            Transform {
                position: Vec3::new(p.0 * half * 0.3, 3.0 + i as f32, p.1 * half * 0.3),
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Light {
                kind: LightKind::Point,
                range: 12.0,
                intensity: 3.0,
                shadows: ShadowType::Soft,
                ..Default::default()
            },
        );
    }
    let cam = scene.spawn("Camera", None);
    scene.insert(cam, Camera::default());
    turn_camera(&mut scene, 0);
    scene
}

/// The synthetic scene's camera, a little further round at each frame.
fn turn_camera(scene: &mut Scene, frame: u32) {
    use glam::Vec3;
    use umbara_scene::components::{Camera, Transform};
    let Some(cam) = scene.active_with::<Camera>().into_iter().next() else {
        return;
    };
    let a = frame as f32 * 0.01;
    let eye = Vec3::new(a.sin() * 30.0, 18.0, a.cos() * 30.0);
    scene.set_transform(
        cam,
        Transform {
            position: eye,
            ..Default::default()
        }
        .looking_at(Vec3::ZERO),
    );
}
