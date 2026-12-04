//! `umbara-cli package`: packages (`.umbarapkg`) made from a project's files, imported into
//! one, and the ones a project has.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use umbara_assets::package::{self, Manifest, Status};

use crate::args::Args;
use crate::session::open_first;

const USAGE: &str = "package export <project> <path>... -o FILE --name N [--author A] \
[--description D] [--version V] [--icon PICTURE] [--no-dependencies] [--project-settings]
       package import <project> <file> [--plan] [--replace-conflicts] [--project-settings]
       package list <project>";

pub fn main(all: &[String]) -> i32 {
    match all.first().map(String::as_str) {
        Some("export") => export(&all[1..]),
        Some("import") => import(&all[1..]),
        Some("list") => list(&all[1..]),
        _ => {
            eprintln!("usage: umbara-cli {USAGE}");
            2
        }
    }
}

/// A file or folder named on the command line: relative to the working folder, the project
/// or `Assets/`.
fn find(root: &Path, assets: &Path, name: &str) -> Option<PathBuf> {
    [assets.join(name), root.join(name), PathBuf::from(name)]
        .into_iter()
        .find(|p| p.exists())
        .and_then(|p| std::path::absolute(p).ok())
}

fn export(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &["no-dependencies", "project-settings"]) else {
        return 2;
    };
    let Ok(s) = open_first(&args, USAGE) else {
        return 2;
    };
    let (Some(out), Some(name)) = (args.get("o").or(args.get("output")), args.get("name")) else {
        eprintln!("usage: umbara-cli {USAGE}");
        return 2;
    };
    let assets = std::path::absolute(s.project.assets()).unwrap_or_else(|_| s.project.assets());
    let mut paths = Vec::new();
    for p in &args.positional[1..] {
        match find(s.root(), &assets, p) {
            Some(f) => paths.push(f),
            None => {
                eprintln!("umbara-cli: no file or folder {p} in the project");
                return 1;
            }
        }
    }
    let mut files = package::expand(&assets, &paths);
    if !args.flag("no-dependencies") {
        files = package::with_dependencies(&s.db, &files);
    }
    // As the editor makes it: 256 pixels at most a side, PNG.
    let icon = match args.get("icon").map(|p| package::icon_png(Path::new(p))) {
        Some(Ok(b)) => Some(b),
        Some(Err(e)) => {
            eprintln!("umbara-cli: --icon {e}");
            return 1;
        }
        None => None,
    };
    let manifest = Manifest {
        name: name.to_owned(),
        author: args.get("author").unwrap_or_default().to_owned(),
        description: args.get("description").unwrap_or_default().to_owned(),
        version: args.get("version").unwrap_or("1.0.0").to_owned(),
        made_with: env!("CARGO_PKG_VERSION").to_owned(),
        files: Vec::new(),
        project: args
            .flag("project-settings")
            .then(|| s.project.package_settings()),
    };
    match package::export(&assets, &files, &manifest, icon.as_deref(), Path::new(out)) {
        Ok(()) => {
            for f in &files {
                println!("Assets/{f}");
            }
            println!("{} files into {out}", files.len());
            0
        }
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}

fn import(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &["plan", "replace-conflicts", "project-settings"]) else {
        return 2;
    };
    let Ok(mut s) = open_first(&args, USAGE) else {
        return 2;
    };
    let Some(file) = args.positional.get(1) else {
        eprintln!("usage: umbara-cli {USAGE}");
        return 2;
    };
    let pkg = match package::read(Path::new(file)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 1;
        }
    };
    let m = &pkg.manifest;
    println!("{} {} by {}", m.name, m.version, m.author);
    // A project as it was made takes a whole game's package whole: its scene and settings
    // in place of the new project's, and its project settings.
    let untouched = s.project.is_untouched();
    let replace = untouched || args.flag("replace-conflicts");
    let settings = m
        .project
        .as_ref()
        .filter(|_| untouched || args.flag("project-settings"));
    let planned = package::plan(&pkg, &s.db);
    for p in &planned {
        let what = match &p.status {
            Status::New => "new".to_owned(),
            Status::Same => "same".to_owned(),
            Status::Changed => "replaces".to_owned(),
            Status::Moved(at) => format!("replaces Assets/{at}"),
            Status::Conflict if replace => {
                "conflict: replaces the other asset at this path".to_owned()
            }
            Status::Conflict => {
                "conflict: another asset has this path, left alone (--replace-conflicts)".to_owned()
            }
        };
        println!("  Assets/{}: {what}", p.path);
    }
    match (&m.project, settings) {
        (Some(_), Some(_)) => println!("  Project settings: applied"),
        (Some(_), None) => println!("  Project settings: left alone (--project-settings)"),
        _ => {}
    }
    if args.flag("plan") {
        return 0;
    }
    let chosen: HashSet<String> = planned
        .iter()
        .filter(|p| replace || p.status != Status::Conflict)
        .map(|p| p.path.clone())
        .collect();
    let imported = match package::install(&pkg, &planned, &chosen, s.root()) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 1;
        }
    };
    println!("Imported {} files", imported.placed.len());
    for f in &imported.rewritten {
        println!("  {f}: refers to the package's assets in place of those replaced");
    }
    // `umbara.toml` may have been, too.
    match umbara_editor::project::Project::open(&s.project.root) {
        Ok(p) => s.project = p,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 1;
        }
    }
    if let Some(settings) = settings {
        let (db, _) = umbara_assets::AssetDb::open(&s.project.assets());
        let exists = |g: &str| db.get(g).is_some();
        match s.project.apply_package_settings(settings, &exists) {
            Ok(notes) => {
                for n in notes {
                    println!("  Project settings: {n}");
                }
            }
            Err(e) => {
                eprintln!("umbara-cli: {e}");
                return 1;
            }
        }
    }
    0
}

fn list(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &[]) else {
        return 2;
    };
    let Ok(s) = open_first(&args, USAGE) else {
        return 2;
    };
    for i in package::installed(s.root()) {
        let m = &i.manifest;
        let missing = i
            .placed
            .iter()
            .filter(|p| !s.project.assets().join(p).exists())
            .count();
        let gone = if missing > 0 {
            format!(", {missing} missing")
        } else {
            String::new()
        };
        println!(
            "{} {} by {} ({} files{gone})",
            m.name,
            m.version,
            m.author,
            i.placed.len()
        );
    }
    0
}
