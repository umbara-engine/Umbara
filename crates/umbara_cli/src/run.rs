//! `run` and `shot`: a scene played without a window, as the editor's Play does (scripts,
//! physics, animation, the interface; sound left out), at a fixed step, with input played
//! back from a script; what scripts log printed, and the game's view captured at the end.

use std::collections::HashSet;

use umbara_scene::Scene;
use umbara_script::{Input, Level, Runtime};

use crate::args::Args;
use crate::session::{Session, open_first};

/// One thing the input script does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Event {
    /// A key or mouse button held from `from` to `to` (seconds); `to == from`: one frame.
    Key { name: String, from: f32, to: f32 },
    /// The mouse moved this much a frame (points; up is positive y) between the times.
    Look { delta: [f32; 2], from: f32, to: f32 },
    /// The pointer at this point from `at` on.
    Pointer { at: f32, pos: [f32; 2] },
}

/// `KEY@T0-T1; KEY@T; look=DX,DY@T0-T1; pointer=X,Y@T`
pub(crate) fn parse_input(spec: &str) -> Result<Vec<Event>, String> {
    let mut out = Vec::new();
    for part in spec.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let (what, when) = part
            .rsplit_once('@')
            .ok_or_else(|| format!("{part:?}: no @time"))?;
        let num = |s: &str| {
            s.trim()
                .parse::<f32>()
                .map_err(|_| format!("{part:?}: {s:?} isn't a number"))
        };
        let (from, to) = match when.split_once('-') {
            Some((a, b)) => (num(a)?, num(b)?),
            None => (num(when)?, num(when)?),
        };
        let pair = |v: &str| -> Result<[f32; 2], String> {
            let (x, y) = v
                .split_once(',')
                .ok_or_else(|| format!("{part:?}: {v:?} isn't X,Y"))?;
            Ok([num(x)?, num(y)?])
        };
        out.push(match what.split_once('=') {
            Some(("look", v)) => Event::Look {
                delta: pair(v)?,
                from,
                to,
            },
            Some(("pointer", v)) => Event::Pointer {
                at: from,
                pos: pair(v)?,
            },
            Some((k, _)) => return Err(format!("{part:?}: no input {k:?}")),
            None => Event::Key {
                name: what.trim().to_lowercase(),
                from,
                to,
            },
        });
    }
    Ok(out)
}

/// The input at time `t` (frame `dt` long), given what was down the frame before.
pub(crate) fn input_at(
    events: &[Event],
    t: f32,
    dt: f32,
    before: &HashSet<String>,
    screen: [f32; 2],
) -> Input {
    let mut input = Input {
        screen,
        mouse: [screen[0] * 0.5, screen[1] * 0.5],
        ..Default::default()
    };
    let mut pointer_at = f32::MIN;
    for e in events {
        match e {
            Event::Key { name, from, to } => {
                // Held through [from, to]; a tap lasts one frame.
                let end = if to > from { *to } else { from + dt * 0.5 };
                if t + dt * 0.5 >= *from && t < end {
                    input.down.insert(name.clone());
                }
            }
            Event::Look { delta, from, to } => {
                if t >= *from && t < *to {
                    input.mouse_delta[0] += delta[0];
                    input.mouse_delta[1] += delta[1];
                }
            }
            Event::Pointer { at, pos } => {
                if t >= *at && *at >= pointer_at {
                    pointer_at = *at;
                    input.mouse = *pos;
                }
            }
        }
    }
    for k in &input.down {
        if !before.contains(k) {
            input.pressed.insert(k.clone());
        }
    }
    for k in before {
        if !input.down.contains(k) {
            input.released.insert(k.clone());
        }
    }
    for (i, b) in input.buttons.iter_mut().enumerate() {
        *b = input.down.contains(&format!("mouse{i}"));
    }
    input
}

pub fn main(all: &[String], shot_only: bool) -> i32 {
    let args = match Args::parse(all, &["dump", "quiet", "ui-only", "stats"]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let usage = if shot_only {
        "shot <project> [scene] -o PNG [--size WxH[,WxH…]] [--edit FILE] [--ui-only]"
    } else {
        "run <project> [scene] [--seconds S] [--input SPEC] [--watch NAME] [--shot PNG] [--edit FILE]"
    };
    let mut s = match open_first(&args, usage) {
        Ok(s) => s,
        Err(c) => return c,
    };
    match play(&mut s, &args, shot_only) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}

/// How many frames of the game a shot shows the end of.
const SHOT_FRAMES: f32 = 2.0;

fn play(s: &mut Session, args: &Args, shot_only: bool) -> Result<i32, String> {
    let mut scene = edited_scene(s, args)?;
    let fps = args.number("fps", 60.0)?.clamp(1.0, 1000.0);
    // A shot is the game's first frames: its scripts started, its animation posed (a clip
    // plays from the frame after it's asked for).
    let seconds = if shot_only {
        SHOT_FRAMES / fps
    } else {
        args.number("seconds", 3.0)?
    };
    let dt = 1.0 / fps;
    let sizes = args.sizes([1280, 720])?;
    let size = sizes[0];
    let screen = [size[0] as f32, size[1] as f32];
    let events = match args.get("input") {
        Some(spec) => parse_input(spec)?,
        None => Vec::new(),
    };
    let shot = args.get("shot").or_else(|| args.get("o"));
    if shot_only && shot.is_none() {
        return Err("shot needs -o PNG".to_owned());
    }
    let watch: Vec<String> = args.all("watch").to_vec();
    let quiet = shot_only || args.flag("quiet");
    let graphics = s.graphics();
    let mut failed = 0;
    let mut rt = if seconds > 0.0 {
        Some(start(s, &scene)?)
    } else {
        None
    };
    let mut ui = umbara_runtime::ui::UiState::default();
    let mut down = HashSet::new();
    let frames = (seconds * fps).round() as u32;
    let mut next_report = 1.0;
    let mut pending: Vec<umbara_script::SceneRequest> = Vec::new();
    // Nothing is drawn while playing: what's laid along splines (a road its colliders take) is
    // made here.
    let mut spline_meshes = umbara_runtime::splines::SplineMeshes::default();
    for f in 0..frames {
        let t = f as f32 * dt;
        let Some(r) = rt.as_mut() else { break };
        let input = input_at(&events, t, dt, &down, screen);
        down.clone_from(&input.down);
        spline_meshes.update(&scene, &s.db, &mut s.cache);
        // The terrains' data (their colliders and scripts read it).
        umbara_runtime::terrain::ensure(&scene, &s.db);
        provide(s, r, &scene);
        let pointer = egui_pos(input.mouse);
        let events = umbara_runtime::ui::interact(
            &mut scene,
            screen,
            &umbara_runtime::ui::ui_input(&input, Some(pointer)),
            &mut ui,
        );
        umbara_runtime::ui::send_events(&scene, r, events);
        umbara_runtime::ui::tell_scripts(&scene, r, &ui);
        let input = umbara_runtime::ui::game_input(&input, &ui);
        r.update(&mut scene, dt, &input);
        umbara_runtime::ui::hear_scripts(&scene, r, &mut ui);
        let _ = r.take_audio_commands();
        failed += print_logs(r, t + dt, quiet);
        // Scene.load and the like: read at once (an asynchronous load too, once its scripts
        // let it take over).
        pending.extend(r.take_scene_requests());
        let mut waiting = Vec::new();
        for req in std::mem::take(&mut pending) {
            if let Some(op) = req.op {
                r.set_load_progress(op, 0.9);
                if !r.activation_allowed(op) {
                    waiting.push(req);
                    continue;
                }
            }
            // A name the game wouldn't find is the script's error, as in the game.
            let path = match s.scene_named(&req.name) {
                Ok(p) => p,
                Err(e) => {
                    println!("[{:6.2}s] error: Scene.load: {e}", t + dt);
                    failed += 1;
                    if let Some(op) = req.op {
                        r.finish_load(op, Some(e));
                    }
                    continue;
                }
            };
            let next = s.load_scene(&path)?;
            let source = umbara_editor::project::ProjectSource(&s.db);
            if req.additive {
                r.add_scene(&mut scene, &next, &req.name, &source);
            } else {
                r.change_scene(&mut scene, next, &source);
            }
            if let Some(op) = req.op {
                r.finish_load(op, None);
            }
            let what = if req.additive { "added scene" } else { "scene" };
            println!("[{:6.2}s] {what}: {}", t + dt, req.name);
        }
        pending = waiting;
        if t + dt >= next_report - 1e-4 {
            next_report += 1.0;
            report(&scene, &watch, t + dt);
        }
    }
    // At the end, unless a second's report just said it.
    let end = frames as f32 * dt;
    if frames > 0 && !watch.is_empty() && (next_report - 1.0 - end).abs() > 1e-3 {
        report(&scene, &watch, end);
    }
    if args.flag("dump") {
        print!("{}", crate::dump::tree(s, &scene, true, rt.as_ref()));
    }
    if let Some(out) = shot {
        let ui_only = args.flag("ui-only");
        for &size in &sizes {
            let file = if sizes.len() > 1 {
                sized_name(out, size)
            } else {
                out.to_owned()
            };
            capture(
                s,
                &scene,
                &graphics,
                size,
                &file,
                end,
                ui_only,
                args.flag("stats"),
            )?;
            println!("wrote {file}");
        }
    }
    Ok(i32::from(failed > 0))
}

fn egui_pos(p: [f32; 2]) -> egui::Pos2 {
    egui::pos2(p[0], p[1])
}

/// The scene the command names (the first positional after the project), with the `--edit`
/// files' changes applied to it in memory: its file stays as it is.
pub(crate) fn edited_scene(s: &mut Session, args: &Args) -> Result<Scene, String> {
    let path = s.scene_path(args.positional.get(1).map(String::as_str))?;
    let mut scene = s.load_scene(&path)?;
    // Changes for this run alone (batch lines: set, spawn, place, scene), on the scene as
    // it's loaded.
    for file in args.all("edit") {
        let text = std::fs::read_to_string(file).map_err(|e| format!("--edit {file}: {e}"))?;
        let said = umbara_editor::scene_edit::apply_lines(
            s,
            &mut scene,
            ".",
            "scene",
            &text,
            &umbara_editor::scene_edit::no_file_ops,
        )
        .map_err(|e| format!("--edit {file}: {e}"))?;
        if !args.flag("quiet") {
            for line in said {
                println!("edit: {line}");
            }
        }
    }
    Ok(scene)
}

/// The scene's scripts' runtime, set up as Play sets it up.
pub(crate) fn start(s: &mut Session, scene: &Scene) -> Result<Runtime, String> {
    let actions = s.input_actions()?;
    let layers = s.project.tags_and_layers.layers.clone();
    let graphics = s.graphics();
    let physics = s.physics();
    let mut rt = Runtime::new(scene, &umbara_editor::project::ProjectSource(&s.db))
        .map_err(|e| format!("scripts can't run: {e}"))?;
    rt.set_input_actions(actions);
    rt.set_layers(&layers);
    rt.set_graphics(&graphics);
    rt.set_physics_settings(&physics);
    Ok(rt)
}

/// What the runtime waits for (meshes for colliders, clips, controllers, physics
/// materials, the scene's navmesh), from the project.
pub(crate) fn provide(s: &mut Session, rt: &mut Runtime, scene: &Scene) {
    if let Some(g) = rt.wanted_navmesh(scene) {
        rt.provide_navmesh(&g, umbara_assets::AssetSource::load_navmesh(&s.db, &g));
    }
    for r in rt.wanted_meshes() {
        if let Some(m) = s.cache.mesh(&s.db, &r) {
            rt.provide_mesh(&r, m);
        }
    }
    for r in rt.wanted_animators() {
        match umbara_runtime::frame::animator(&s.db, &mut s.cache, &r) {
            Some(c) => rt.provide_animator(&r, c),
            None => rt.missing_animation(&r, "animator controller"),
        }
    }
    for r in rt.wanted_animation_clips() {
        match umbara_runtime::frame::animation_clip(&s.db, &mut s.cache, &r) {
            Some(c) => rt.provide_animation_clip(&r, c),
            None => rt.missing_animation(&r, "animation clip"),
        }
    }
    for r in rt.wanted_physics_materials() {
        if let Some(m) = umbara_runtime::frame::physics_material(&s.db, &mut s.cache, &r) {
            rt.provide_physics_material(&r, m);
        }
    }
}

/// Prints what the scripts logged; how many were errors.
pub(crate) fn print_logs(rt: &mut Runtime, t: f32, quiet: bool) -> usize {
    let mut errors = 0;
    for l in rt.take_logs() {
        let level = match l.level {
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => {
                errors += 1;
                "error"
            }
        };
        if !quiet || l.level != Level::Info {
            println!("[{t:6.2}s] {level}: {}", l.text);
        }
    }
    errors
}

/// Where each watched entity is: its world position, rotation (degrees) and whether active.
fn report(scene: &Scene, watch: &[String], t: f32) {
    for name in watch {
        let Some(e) = scene.find(name) else {
            println!("[{t:6.2}s] {name}: not in the scene");
            continue;
        };
        let (_, r, p) = scene.global_matrix(e).to_scale_rotation_translation();
        let (y, x, z) = r.to_euler(glam::EulerRot::YXZ);
        println!(
            "[{t:6.2}s] {name}: position ({:.2}, {:.2}, {:.2}) rotation ({:.0}, {:.0}, {:.0}){}",
            p.x,
            p.y,
            p.z,
            x.to_degrees(),
            y.to_degrees(),
            z.to_degrees(),
            if scene.active_in_hierarchy(e) {
                ""
            } else {
                " inactive"
            }
        );
    }
}

/// `out` with the size before its extension: `hud.png` at 1920x1080 is `hud-1920x1080.png`.
fn sized_name(out: &str, size: [u32; 2]) -> String {
    let p = std::path::Path::new(out);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let name = format!("{stem}-{}x{}{ext}", size[0], size[1]);
    match p.parent().filter(|d| !d.as_os_str().is_empty()) {
        Some(dir) => dir.join(name).to_string_lossy().into_owned(),
        None => name,
    }
}

/// The game's view of `scene` (its cameras and interface, or only the interface over grey)
/// as a PNG.
#[allow(clippy::too_many_arguments)]
fn capture(
    s: &mut Session,
    scene: &Scene,
    graphics: &umbara_scene::settings::GraphicsSettings,
    size: [u32; 2],
    out: &str,
    time: f32,
    ui_only: bool,
    stats: bool,
) -> Result<(), String> {
    use umbara_render::wgpu;
    let instance = wgpu::Instance::new(umbara_render::gpu::instance_descriptor());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(|e| format!("no GPU: {e}"))?;
    // Buffers as big as the editor's: a big scene's realtime light is traced as there.
    // Rays by the GPU's ray-tracing hardware where it has it, as the editor traces them.
    let mut d = wgpu::DeviceDescriptor {
        required_limits: umbara_render::gpu::limits(&adapter.limits()),
        ..Default::default()
    };
    umbara_render::gpu::ask_features(&adapter, &mut d);
    let (device, queue) = pollster::block_on(adapter.request_device(&d))
        .map_err(|e| format!("no GPU device: {e}"))?;
    let mut renderer = umbara_render::Renderer::new(&device, &queue);
    let img = if ui_only {
        umbara_runtime::capture::capture_ui(
            &mut renderer,
            &device,
            &queue,
            scene,
            &s.db,
            &mut s.cache,
            size,
            [0.18, 0.19, 0.21, 1.0],
        )
    } else {
        umbara_runtime::capture::capture_with_stats(
            &mut renderer,
            &device,
            &queue,
            scene,
            &s.db,
            &mut s.cache,
            graphics,
            size,
            time,
        )
        .map(|(img, st)| {
            if stats {
                println!(
                    "drawn: {} objects, {} triangles in view; occlusion culling left out {}; {} static batches of {} entities",
                    st.objects, st.triangles, st.occlusion_culled, st.batches, st.batched
                );
                for (mesh, n, tris) in &st.heaviest {
                    println!("  {tris:>9} triangles  {n:>4}×  {mesh}");
                }
            }
            img
        })
    }
    .ok_or("the GPU gave nothing back")?;
    let png = umbara_assets::pak::encode_png(&img)?;
    std::fs::write(out, png).map_err(|e| format!("{out}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keys held and tapped, the mouse moved, the pointer placed: frame by frame.
    #[test]
    fn input_scripts_play_back_frame_by_frame() {
        let ev = parse_input("w@0.5-1; space@0.75; look=4,-2@0-0.25; pointer=10,20@0.5");
        let Ok(ev) = ev else {
            unreachable!("{:?}", ev.err());
        };
        assert_eq!(ev.len(), 4);
        let dt = 0.25;
        let screen = [100.0, 50.0];
        let mut down = HashSet::new();
        let mut at = |t: f32| {
            let i = input_at(&ev, t, dt, &down, screen);
            down.clone_from(&i.down);
            i
        };
        let i0 = at(0.0);
        assert!(i0.down.is_empty() && i0.mouse_delta == [4.0, -2.0]);
        assert_eq!(i0.mouse, [50.0, 25.0], "the middle until placed");
        let i1 = at(0.25);
        assert_eq!(i1.mouse_delta, [0.0, 0.0]);
        let i2 = at(0.5);
        assert!(i2.pressed.contains("w") && i2.mouse == [10.0, 20.0]);
        let i3 = at(0.75);
        assert!(i3.down.contains("w") && i3.pressed.contains("space"));
        let i4 = at(1.0);
        assert!(i4.released.contains("w") && i4.released.contains("space"));
        assert!(parse_input("w").is_err() && parse_input("fly=1,2@0").is_err());
    }
}
