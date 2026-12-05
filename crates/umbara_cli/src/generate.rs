//! `generate`: a generator script run once, without a scene, with the scripting API: it
//! makes meshes and textures from code and saves them into the project (`Model.save`,
//! `texture:save`) as models and images, imported, placed and built like any other. What
//! an agent or a build runs to make a project's art from code, again whenever it changes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use umbara_scene::Scene;
use umbara_script::{Level, Runtime};

use crate::args::Args;
use crate::session::open_first;

const USAGE: &str = "generate <project> <script.luau> [--arg NAME=VALUE]... [--timeout S]";

/// The script: as given (from where the command runs), or under the project.
fn script_path(given: &str, root: &Path) -> PathBuf {
    let p = PathBuf::from(given);
    if p.is_file() { p } else { root.join(given) }
}

pub fn main(args: &[String]) -> i32 {
    let a = match Args::parse(args, &[]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli generate: {e}");
            return 2;
        }
    };
    let s = match open_first(&a, USAGE) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let Some(script) = a.positional.get(1) else {
        eprintln!("usage: umbara-cli {USAGE}");
        return 2;
    };
    let path = script_path(script, &s.project.root);
    if !path.is_file() {
        eprintln!("umbara-cli generate: there's no script {script}");
        return 1;
    }
    let mut pairs = Vec::new();
    for kv in a.all("arg") {
        match kv.split_once('=') {
            Some((k, v)) => pairs.push((k.trim().to_owned(), v.to_owned())),
            None => {
                eprintln!("umbara-cli generate: --arg {kv:?} isn't NAME=VALUE");
                return 2;
            }
        }
    }
    let timeout = match a.number("timeout", 600.0) {
        Ok(t) => Duration::from_secs_f32(t.max(1.0)),
        Err(e) => {
            eprintln!("umbara-cli generate: {e}");
            return 2;
        }
    };
    let mut scene = Scene::new("generate");
    let mut rt = match Runtime::new(&scene, &umbara_editor::project::ProjectSource(&s.db)) {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("umbara-cli generate: {e}");
            return 1;
        }
    };
    let result = rt.run_generator(&mut scene, &path, &pairs, timeout);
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
        println!("{level}: {}", l.text);
    }
    if let Err(e) = result {
        eprintln!("error: {e}");
        return 1;
    }
    i32::from(errors > 0)
}
