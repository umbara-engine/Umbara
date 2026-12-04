//! `umbara-cli probes`: a scene's reflection probes baked, as Lighting > Bake Reflection
//! Probes bakes them (see `umbara_runtime::frame::bake_view`).

use umbara_render::wgpu;
use umbara_scene::Entity;
use umbara_scene::components::{ProbeRef, ReflectionProbe};

use crate::args::Args;
use crate::session;

const USAGE: &str = "probes <project> <scene> [--clear]";

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(all, &["clear"]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match session::open_first(&args, USAGE) {
        Ok(s) => s,
        Err(code) => return code,
    };
    match run(&mut s, &args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("probes failed: {e}");
            1
        }
    }
}

fn run(s: &mut session::Session, args: &Args) -> Result<(), String> {
    let path = s.scene_path(args.positional.get(1).map(String::as_str))?;
    let mut scene = s.load_scene(&path)?;
    let rel = s.rel(&path);
    let save = |scene: &umbara_scene::Scene| -> Result<(), String> {
        umbara_assets::write_atomic(&path, scene.to_ron()?).map_err(|e| format!("{rel}: {e}"))
    };
    // As the editor bakes: every enabled probe that's active.
    let probes: Vec<Entity> = scene
        .walk()
        .into_iter()
        .filter(|&e| {
            scene.get::<ReflectionProbe>(e).is_some_and(|p| p.enabled)
                && scene.active_in_hierarchy(e)
        })
        .collect();
    if args.flag("clear") {
        for &e in &probes {
            if let Some(mut p) = scene.get::<ReflectionProbe>(e) {
                p.baked = ProbeRef::default();
                scene.insert(e, p);
            }
        }
        save(&scene)?;
        println!("{rel}: {} cleared", probes_count(probes.len()));
        return Ok(());
    }
    if probes.is_empty() {
        println!("{rel}: no reflection probes to bake");
        return Ok(());
    }
    let started = std::time::Instant::now();
    let graphics = s.graphics();
    let (template, items) =
        umbara_runtime::frame::bake_view(&scene, &s.db, &mut s.cache, &graphics);
    let instance = wgpu::Instance::new(umbara_render::gpu::instance_descriptor());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(|e| format!("no GPU: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: umbara_render::gpu::limits(&adapter.limits()),
        ..Default::default()
    }))
    .map_err(|e| format!("no GPU device: {e}"))?;
    let mut renderer = umbara_render::Renderer::new(&device, &queue);
    let stem = path
        .file_stem()
        .map_or_else(|| "Scene".to_owned(), |s| s.to_string_lossy().into_owned());
    let dir = path.with_file_name(format!("{stem} Probes"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", s.rel(&dir)))?;
    let mut written = Vec::new();
    for &e in &probes {
        let center = scene.global_matrix(e).transform_point3(glam::Vec3::ZERO);
        let mask = scene
            .get::<ReflectionProbe>(e)
            .map_or(u32::MAX, |p| p.culling_mask);
        let image = renderer
            .bake_probe(&template, &items, center, mask)
            .ok_or_else(|| format!("{}: the probe couldn't be read back", scene.name(e)))?;
        let file = dir.join(format!("Probe {}.uprobe", scene.id(e).0));
        umbara_assets::write_atomic(&file, image.to_bytes())
            .map_err(|err| format!("{}: {err}", s.rel(&file)))?;
        written.push((e, file));
    }
    s.db.refresh();
    for (e, file) in &written {
        let guid =
            s.db.guid(file)
                .map(str::to_owned)
                .ok_or_else(|| format!("{}: not an asset", s.rel(file)))?;
        if let Some(mut p) = scene.get::<ReflectionProbe>(*e) {
            p.baked = ProbeRef::new(guid);
            scene.insert(*e, p);
        }
    }
    save(&scene)?;
    println!(
        "baked {} into {} in {:.1} s",
        probes_count(written.len()),
        s.rel(&dir),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// "1 reflection probe", "3 reflection probes".
fn probes_count(n: usize) -> String {
    format!("{n} reflection probe{}", if n == 1 { "" } else { "s" })
}
