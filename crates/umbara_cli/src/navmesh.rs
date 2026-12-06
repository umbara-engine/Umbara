//! `umbara-cli navmesh`: a scene's navmesh baked, as Window > Navigation bakes it (see
//! `umbara_runtime::navigation`).

use umbara_scene::components::NavMeshRef;

use crate::args::Args;
use crate::session;

const USAGE: &str = "navmesh <project> <scene> [--radius M] [--height M] [--climb M] [--slope DEG] [--cell M] [--clear]";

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
            eprintln!("navmesh failed: {e}");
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
        scene.settings.navigation.data = NavMeshRef::default();
        save(&scene)?;
        println!("{rel}: navmesh cleared");
        return Ok(());
    }
    let n = &mut scene.settings.navigation;
    for (flag, field) in [
        ("radius", &mut n.agent_radius),
        ("height", &mut n.agent_height),
        ("climb", &mut n.max_climb),
        ("slope", &mut n.max_slope),
        ("cell", &mut n.cell_size),
    ] {
        if let Some(v) = args.get(flag) {
            *field = v
                .parse()
                .map_err(|_| format!("--{flag}: {v:?} isn't a number"))?;
        }
    }
    let started = std::time::Instant::now();
    let mesh = umbara_runtime::navigation::bake(&scene, &s.db, &mut s.cache)?;
    let file = umbara_runtime::navigation::file_for(&path);
    let bytes = mesh.to_bytes();
    umbara_assets::write_atomic(&file, &bytes).map_err(|e| format!("{}: {e}", s.rel(&file)))?;
    s.db.refresh();
    let guid =
        s.db.guid(&file)
            .map(str::to_owned)
            .ok_or_else(|| format!("{}: not an asset", s.rel(&file)))?;
    scene.settings.navigation.data = NavMeshRef::new(guid);
    save(&scene)?;
    println!(
        "baked {} in {:.2} s: {}, {} KB",
        s.rel(&file),
        started.elapsed().as_secs_f64(),
        umbara_runtime::navigation::summary(&mesh),
        bytes.len() / 1024
    );
    Ok(())
}
