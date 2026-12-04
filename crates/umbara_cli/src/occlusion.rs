//! `umbara-cli occlusion`: a scene's occlusion culling baked, as Window > Occlusion Culling
//! bakes it (see `umbara_runtime::occlusion`).

use umbara_render::wgpu;
use umbara_runtime::occlusion::{self, BakeSettings};
use umbara_scene::components::OcclusionRef;

use crate::args::Args;
use crate::session;

const USAGE: &str = "occlusion <project> <scene> [--cell M] [--resolution N] [--clear] [--plan]";

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(all, &["clear", "plan"]) {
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
            eprintln!("occlusion failed: {e}");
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
    if args.flag("clear") {
        scene.settings.occlusion.data = OcclusionRef::default();
        save(&scene)?;
        println!("{rel}: occlusion culling cleared");
        return Ok(());
    }
    let o = &mut scene.settings.occlusion;
    if let Some(c) = args.get("cell") {
        o.cell_size = c
            .parse()
            .map_err(|_| format!("--cell: {c:?} isn't a number"))?;
    }
    if let Some(r) = args.get("resolution") {
        o.resolution = r
            .parse()
            .map_err(|_| format!("--resolution: {r:?} isn't a number"))?;
    }
    let settings = BakeSettings {
        cell: o.cell_size,
        resolution: o.resolution,
    };
    let started = std::time::Instant::now();
    let prepared = occlusion::prepare(&scene, &s.db, &mut s.cache, settings)?;
    let (baked, cells) = prepared.cells();
    let (origin, [nx, ny, nz]) = prepared.grid();
    println!(
        "{} occluder triangles, {} occludees, {baked} cells of {} m baked (of {nx}x{ny}x{nz} \
         = {cells}, from {:.1},{:.1},{:.1})",
        prepared.occluders(),
        prepared.occludees(),
        settings.cell,
        origin.x,
        origin.y,
        origin.z
    );
    if args.flag("plan") {
        return Ok(());
    }
    let instance = wgpu::Instance::new(umbara_render::gpu::instance_descriptor());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(|e| format!("no GPU: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(|e| format!("no GPU device: {e}"))?;
    let mut tenth = 0;
    let data = prepared.bake(&device, &queue, &mut |done, all| {
        let now = done * 10 / all.max(1);
        if now > tenth {
            tenth = now;
            println!("{}% ({done} of {all} corners)", now * 10);
        }
        true
    })?;
    let stem = path
        .file_stem()
        .map_or_else(|| "Scene".to_owned(), |s| s.to_string_lossy().into_owned());
    let file = path.with_file_name(format!("{stem} Occlusion.uocc"));
    let bytes = data.to_bytes();
    umbara_assets::write_atomic(&file, &bytes).map_err(|e| format!("{}: {e}", s.rel(&file)))?;
    s.db.refresh();
    let guid =
        s.db.guid(&file)
            .map(str::to_owned)
            .ok_or_else(|| format!("{}: not an asset", s.rel(&file)))?;
    scene.settings.occlusion.data = OcclusionRef::new(guid);
    save(&scene)?;
    println!(
        "baked {} in {:.1} s: {} different sets seen, {} KB",
        s.rel(&file),
        started.elapsed().as_secs_f64(),
        data.sets.len(),
        bytes.len() / 1024
    );
    Ok(())
}
