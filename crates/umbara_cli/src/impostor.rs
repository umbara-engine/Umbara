//! `umbara-cli impostor`: a model or prefab's impostor, as Window > Impostor Generator makes
//! it (its atlases, material and a prefab with the original and the card as LODs).

use umbara_editor::impostor::{Captured, ImpostorSettings, generate};
use umbara_render::wgpu;

use crate::args::Args;
use crate::session;

const USAGE: &str = "impostor <project> <model|prefab> [--output DIR] [--resolution N] \
                     [--latitudes N] [--longitudes N] [--lod H] [--cull H] [--normals S] \
                     [--cutoff A] [--smoothing S]";

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(all, &[]) {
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
    let guid = s
        .asset(asset)
        .ok_or_else(|| format!("{asset} isn't an asset of the project"))?;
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
    };
    // Beside the source, or where --output says (under the project).
    let dir = match args.get("output") {
        Some(o) => s.root().join(o),
        None => {
            s.db.path(&guid)
                .and_then(std::path::Path::parent)
                .map(std::path::Path::to_owned)
                .ok_or("the asset has no folder")?
        }
    };
    let instance = wgpu::Instance::new(umbara_render::gpu::instance_descriptor());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
        .map_err(|e| format!("no GPU: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .map_err(|e| format!("no GPU device: {e}"))?;
    let source = Captured::asset(&s.db, &mut s.cache, &guid)?;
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
    println!("made {}", s.rel(&g.prefab));
    Ok(())
}
