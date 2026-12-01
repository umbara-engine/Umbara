//! `umbara-cli package`: packages (`.umbarapkg`) made from a project's files, imported into
//! one, and the ones a project has.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use umbara_assets::package::{self, Manifest, Status};

use crate::args::Args;
use crate::session::open_first;

const USAGE: &str = "package export <project> <path>... -o FILE --name N [--author A] \
[--description D] [--version V] [--icon PICTURE] [--no-dependencies]
       package import <project> <file> [--plan]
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
    let Ok(args) = Args::parse(all, &["no-dependencies"]) else {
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
    let Ok(args) = Args::parse(all, &["plan"]) else {
        return 2;
    };
    let Ok(s) = open_first(&args, USAGE) else {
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
    let planned = package::plan(&pkg, &s.db);
    for p in &planned {
        let what = match &p.status {
            Status::New => "new".to_owned(),
            Status::Same => "same".to_owned(),
            Status::Changed => "replaces".to_owned(),
            Status::Moved(at) => format!("replaces Assets/{at}"),
            Status::Conflict => "conflict: another asset has this path, left alone".to_owned(),
        };
        println!("  Assets/{}: {what}", p.path);
    }
    if args.flag("plan") {
        return 0;
    }
    let chosen: HashSet<String> = planned.iter().map(|p| p.path.clone()).collect();
    match package::install(&pkg, &planned, &chosen, s.root()) {
        Ok(i) => {
            println!("Imported {} files", i.placed.len());
            0
        }
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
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
