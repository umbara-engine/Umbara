//! `umbara-cli probes`: a scene's reflection probes and light probe groups baked, as
//! Lighting > Bake Reflection Probes and Bake Light Probes bake them (see
//! `umbara_runtime::frame::bake_view`).

use umbara_render::wgpu;
use umbara_scene::components::{LightProbeGroup, LightProbeMode, ProbeRef, ReflectionProbe};
use umbara_scene::{Entity, Scene};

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
    let save = |scene: &Scene| -> Result<(), String> {
        umbara_assets::write_atomic(&path, scene.to_ron()?).map_err(|e| format!("{rel}: {e}"))
    };
    // As the editor bakes: every enabled probe and baked group that's active.
    let probes: Vec<Entity> = scene
        .walk()
        .into_iter()
        .filter(|&e| {
            scene.get::<ReflectionProbe>(e).is_some_and(|p| p.enabled)
                && scene.active_in_hierarchy(e)
        })
        .collect();
    let groups: Vec<Entity> = scene
        .walk()
        .into_iter()
        .filter(|&e| {
            scene
                .get::<LightProbeGroup>(e)
                .is_some_and(|g| g.enabled && g.mode == LightProbeMode::Baked)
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
        for &e in &groups {
            if let Some(mut g) = scene.get::<LightProbeGroup>(e) {
                g.baked = Vec::new();
                g.baked_grid = [0; 3];
                scene.insert(e, g);
            }
        }
        save(&scene)?;
        println!(
            "{rel}: {} and {} cleared",
            probes_count(probes.len()),
            groups_count(groups.len())
        );
        return Ok(());
    }
    if probes.is_empty() && groups.is_empty() {
        println!("{rel}: no reflection probes or light probe groups to bake");
        return Ok(());
    }
    let started = std::time::Instant::now();
    let graphics = s.graphics();
    let (template, items) =
        umbara_runtime::frame::bake_view(&scene, &s.db, &mut s.cache, &graphics);
    let instance = wgpu::Instance::new(umbara_render::gpu::instance_descriptor());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(|e| format!("no GPU: {e}"))?;
    // Rays by the GPU's ray-tracing hardware where it has it, as the editor traces them.
    let mut d = wgpu::DeviceDescriptor {
        required_limits: umbara_render::gpu::limits(&adapter.limits()),
        ..Default::default()
    };
    umbara_render::gpu::ask_ray_query(&adapter, &mut d);
    let (device, queue) = pollster::block_on(adapter.request_device(&d))
        .map_err(|e| format!("no GPU device: {e}"))?;
    let mut renderer = umbara_render::Renderer::new(&device, &queue);
    if !probes.is_empty() {
        let stem = path
            .file_stem()
            .map_or_else(|| "Scene".to_owned(), |s| s.to_string_lossy().into_owned());
        let dir = path.with_file_name(format!("{stem} Probes"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", s.rel(&dir)))?;
        let mut written = Vec::new();
        for &e in &probes {
            let center = scene.global_matrix(e).transform_point3(glam::Vec3::ZERO);
            let Some(p) = scene.get::<ReflectionProbe>(e) else {
                continue;
            };
            // From its panorama, or the scene.
            let image = if p.image.0.is_empty() {
                renderer.bake_probe(&template, &items, center, p.culling_mask)
            } else {
                let panorama = s.cache.image(&s.db, &p.image.0).ok_or_else(|| {
                    format!("{}: its image {:?} can't be read", scene.name(e), p.image.0)
                })?;
                renderer.bake_probe_from_panorama(&panorama)
            }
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
        println!("baked {} into {}", probes_count(written.len()), s.rel(&dir));
    }
    // Each group's probes, as the editor bakes them: what a reflection probe at each would
    // see, as spherical harmonics, kept in the group; again for each bounce.
    if !groups.is_empty() {
        let mut items = items;
        let lit = umbara_runtime::frame::bake_light_probes(
            &mut scene,
            &groups,
            &template,
            &mut items,
            &mut |view, items, at| renderer.bake_light_probe(view, items, at),
        )?;
        let bounces = scene.settings.light_probes.bounces.max(1);
        println!(
            "baked {} light probe{} in {} ({bounces} bounce{})",
            lit,
            if lit == 1 { "" } else { "s" },
            groups_count(groups.len()),
            if bounces == 1 { "" } else { "s" }
        );
    }
    save(&scene)?;
    println!("in {:.1} s", started.elapsed().as_secs_f64());
    Ok(())
}

/// "1 reflection probe", "3 reflection probes".
fn probes_count(n: usize) -> String {
    format!("{n} reflection probe{}", if n == 1 { "" } else { "s" })
}

/// "1 light probe group", "3 light probe groups".
fn groups_count(n: usize) -> String {
    format!("{n} light probe group{}", if n == 1 { "" } else { "s" })
}
