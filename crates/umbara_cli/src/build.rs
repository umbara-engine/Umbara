//! `umbara-cli build`: the game, as File > Build Settings would make it.

use crate::args::Args;
use crate::session::{self, Session};

const USAGE: &str =
    "build <project> [--output DIR] [--scene SCENE] [--platform windows|linux|macos|web]";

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
    match build(&mut s, &args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("build failed: {e}");
            1
        }
    }
}

fn build(s: &mut Session, args: &Args) -> Result<(), String> {
    // The scenes as their models and prefabs are now. One that can't be read is said, and
    // only stops the build if the build has it.
    let (said, failed) = crate::edit::sync_scenes(s, None)?;
    for line in said {
        println!("{line}");
    }
    for e in failed {
        println!("warning: {e}");
    }
    let settings = umbara_editor::build_window::Settings {
        input: s.input_actions()?.to_ron()?,
        graphics: s.graphics().to_toml(),
        physics: s.physics().to_toml(),
    };
    // With no Scenes In Build: the one named, else the one the editor had open last.
    let scene = s.scene_path(args.get("scene"))?;
    let open_scene = s.db.guid(&scene).map(str::to_owned);
    // For another platform than the settings say, this once.
    if let Some(name) = args.get("platform") {
        s.project.build.platform =
            umbara_runtime::export::Platform::named(name).ok_or_else(|| {
                format!("there's no platform \"{name}\" (windows, linux, macos or web)")
            })?;
    }
    let mut plan = umbara_editor::build_window::plan(&s.project, settings, open_scene)?;
    if let Some(out) = args.get("output") {
        plan.output = std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(out);
    }
    let started = std::time::Instant::now();
    let built = umbara_runtime::export::export(
        &s.db,
        plan.manifest,
        plan.platform,
        &plan.template,
        &plan.output,
    )?;
    for note in &built.notes {
        println!("warning: {note}");
    }
    for line in built.report.lines() {
        println!("{line}");
    }
    println!(
        "built {} for {} in {:.1} s: {} ({})",
        plan.name,
        plan.platform.label(),
        started.elapsed().as_secs_f32(),
        // Without Windows' `\\?\` prefix of a canonical path.
        built.exe.display().to_string().trim_start_matches(r"\\?\"),
        umbara_runtime::export::size_text(built.pak_size),
    );
    Ok(())
}
