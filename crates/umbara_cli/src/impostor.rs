//! `umbara-cli impostor`: a model or prefab's impostor, or a scene entity's as it is placed,
//! as Window > Impostor Generator makes it (its atlases, material and a prefab with the
//! original and the card as LODs).

use umbara_editor::impostor::{Captured, ImpostorSettings, generate};
use umbara_render::wgpu;

use crate::args::Args;
use crate::session;

const USAGE: &str = "impostor <project> <model|prefab|entity> [--scene SCENE] [--output DIR]                      [--resolution N] \
                     [--latitudes N] [--longitudes N] [--lod H] [--cull H] [--normals S] \
                     [--cutoff A] [--smoothing S] [--replace]";

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(all, &["replace"]) {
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
            eprintln!("impostor failed: {e}");
            1
        }
    }
}

fn number<T: std::str::FromStr>(args: &Args, name: &str, default: T) -> Result<T, String> {
    match args.get(name) {
        Some(v) => v
            .parse()
            .map_err(|_| format!("--{name}: {v:?} isn't a number")),
        None => Ok(default),
    }
}

fn run(s: &mut session::Session, args: &Args) -> Result<(), String> {
    let Some(asset) = args.positional.get(1) else {
        return Err(format!("which model or prefab? usage: umbara-cli {USAGE}"));
    };
    let d = ImpostorSettings::default();
    let settings = ImpostorSettings {
        resolution: number(args, "resolution", d.resolution)?,
        latitudes: number(args, "latitudes", d.latitudes)?,
        longitudes: number(args, "longitudes", d.longitudes)?,
        lod: number(args, "lod", d.lod)?,
        cull: number(args, "cull", d.cull)?,
        normal_strength: number(args, "normals", d.normal_strength)?,
        cutoff: number(args, "cutoff", d.cutoff)?,
        view_smoothing: number(args, "smoothing", d.view_smoothing)?,
        replace: args.flag("replace"),
    };
    // With --scene, an entity of it as it is there (its pose, what's on it); else a model or
    // prefab of the project. Made beside it (or the scene), or where --output says.
    let (source, beside) = match args.get("scene") {
        Some(scene) => {
            let path = s.scene_path(Some(scene))?;
            let loaded = s.load_scene(&path)?;
            let e = crate::edit::entity(&loaded, asset)?;
            (Captured::entity(&loaded, e), path)
        }
        None => {
            let guid = s
                .asset(asset)
                .ok_or_else(|| format!("{asset} isn't an asset of the project"))?;
            let path = s.db.path(&guid).ok_or("the asset has no file")?.to_owned();
            (Captured::asset(&s.db, &mut s.cache, &guid)?, path)
        }
    };
    let dir = match args.get("output") {
        Some(o) => s.root().join(o),
        None => beside
            .parent()
            .map(std::path::Path::to_owned)
            .ok_or("the source has no folder")?,
    };
    let instance = wgpu::Instance::new(umbara_render::gpu::instance_descriptor());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(|e| format!("no GPU: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .map_err(|e| format!("no GPU device: {e}"))?;
    let g = generate(
        &mut s.db,
        &mut s.cache,
        &device,
        &queue,
        &source,
        &dir,
        &settings,
    )?;
    let l = g.layout;
    println!(
        "{} views of {} pixels in a {}x{} atlas ({:.0}% of it used, {:.0}% covered by the model)",
        l.views(),
        l.tile - 4,
        l.resolution,
        l.resolution,
        l.occupancy() * 100.0,
        g.coverage * 100.0
    );
    println!(
        "made {} (its card {:.3} across from its centre)",
        s.rel(&g.prefab),
        g.radius
    );
    Ok(())
}
