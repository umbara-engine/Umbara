//! Assets by GUID and path, what refers to one, and new projects.

use umbara_assets::AssetKind;

use crate::args::Args;
use crate::session::open_first;

pub fn guid(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &[]) else {
        return 2;
    };
    let Ok(s) = open_first(&args, "guid <project> <path>") else {
        return 2;
    };
    let Some(name) = args.positional.get(1) else {
        eprintln!("usage: umbara-cli guid <project> <path>");
        return 2;
    };
    match s.file(name).and_then(|p| s.db.guid(&p).map(str::to_owned)) {
        Some(g) => {
            println!("{g}");
            0
        }
        None => {
            eprintln!("umbara-cli: {name} isn't an asset of the project");
            1
        }
    }
}

pub fn path(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &[]) else {
        return 2;
    };
    let Ok(s) = open_first(&args, "path <project> <guid>") else {
        return 2;
    };
    let Some(g) = args.positional.get(1) else {
        eprintln!("usage: umbara-cli path <project> <guid>");
        return 2;
    };
    let guid = g.split('#').next().unwrap_or(g);
    match s.db.path(guid) {
        Some(p) => {
            println!("{}", s.rel(p));
            0
        }
        None => {
            eprintln!("umbara-cli: no asset {guid}");
            1
        }
    }
}

/// The assets whose text names the GUID (scenes, prefabs, materials, clips…).
pub fn refs(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &[]) else {
        return 2;
    };
    let Ok(s) = open_first(&args, "refs <project> <guid|path>") else {
        return 2;
    };
    let Some(name) = args.positional.get(1) else {
        eprintln!("usage: umbara-cli refs <project> <guid|path>");
        return 2;
    };
    let Some(guid) = s.asset(name) else {
        eprintln!("umbara-cli: {name} isn't an asset of the project");
        return 1;
    };
    let mut found = 0;
    for a in s.db.all() {
        // Binary files name nothing (a synth's file is text: it can name the clips it plays).
        if matches!(
            a.kind,
            AssetKind::Texture | AssetKind::Model | AssetKind::Audio | AssetKind::Font
        ) && !umbara_assets::is_synth(&a.path)
        {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&a.path) else {
            continue;
        };
        let lines: Vec<usize> = text
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains(&guid))
            .map(|(i, _)| i + 1)
            .collect();
        if !lines.is_empty() {
            found += 1;
            let at: Vec<String> = lines.iter().map(ToString::to_string).collect();
            println!("{}:{}", s.rel(&a.path), at.join(","));
        }
    }
    if found == 0 {
        eprintln!(
            "nothing refers to {}",
            s.db.path(&guid).map_or(guid.clone(), |p| s.rel(p))
        );
    }
    0
}

pub fn new(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &[]) else {
        return 2;
    };
    let [folder, name, ..] = args.positional.as_slice() else {
        eprintln!("usage: umbara-cli new <folder> <name>");
        return 2;
    };
    let parent = std::path::Path::new(folder);
    if let Err(e) = std::fs::create_dir_all(parent) {
        eprintln!("umbara-cli: {folder}: {e}");
        return 1;
    }
    match umbara_editor::project::Project::create(parent, name) {
        Ok(mut p) => {
            let (db, _) = umbara_assets::AssetDb::open(&p.assets());
            if let Err(e) = p.ensure_settings(&db) {
                eprintln!("umbara-cli: {e}");
            }
            println!("{}", p.root.display());
            0
        }
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}

/// What an asset holds, with the references to its parts: a model's meshes, images,
/// materials, skeletons and animations; a texture's size and frames; a clip's length.
pub fn info(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &[]) else {
        return 2;
    };
    let Ok(mut s) = open_first(&args, "info <project> <asset>") else {
        return 2;
    };
    let Some(name) = args.positional.get(1) else {
        eprintln!("usage: umbara-cli info <project> <asset>");
        return 2;
    };
    let Some(guid) = s.asset(name) else {
        eprintln!("umbara-cli: {name} isn't an asset of the project");
        return 1;
    };
    let Some(a) = s.db.get(&guid).cloned() else {
        return 1;
    };
    println!("{} ({:?}) {guid}", s.rel(&a.path), a.kind);
    match a.kind {
        AssetKind::Model => match s.cache.model(&s.db, &guid) {
            Ok(m) => {
                for (i, mesh) in m.meshes.iter().enumerate() {
                    let d = &mesh.data;
                    println!(
                        "  mesh {guid}#m{i} {:?}: {} vertices, {} triangles{}{}",
                        mesh.name,
                        d.positions.len(),
                        d.indices.len() / 3,
                        if d.is_skinned() { ", skinned" } else { "" },
                        if d.has_morphs() {
                            format!(", {} morph targets", d.morphs.len())
                        } else {
                            String::new()
                        }
                    );
                }
                for (i, mesh) in m.meshes.iter().enumerate() {
                    let mat = &mesh.material;
                    let to = mat.remap.as_ref().map_or_else(String::new, |r| {
                        let path = s.db.path(r).map_or_else(|| r.clone(), |p| s.rel(p));
                        format!(" -> {path}")
                    });
                    println!("  material {guid}#mat{i} {:?}{to}", mat.name);
                }
                for (i, img) in m.images.iter().enumerate() {
                    println!("  image {guid}#t{i}: {} × {}", img.width, img.height);
                }
                for (i, sk) in m.skins.iter().enumerate() {
                    println!(
                        "  skeleton {guid}#s{i} {:?}: {} bones",
                        sk.name,
                        sk.joints.len()
                    );
                }
                for (i, an) in m.animations.iter().enumerate() {
                    println!(
                        "  animation {guid}#a{i} {:?}: {:.2} s, {} channels",
                        an.name,
                        an.length(),
                        an.channels.len()
                    );
                }
                // Its parts (the nodes with meshes), by the path --hide takes.
                for n in (0..m.nodes.len()).filter(|&n| !m.nodes[n].meshes.is_empty()) {
                    println!(
                        "  part {}{}",
                        m.node_path(n),
                        if m.nodes[n].hidden { " (hidden)" } else { "" }
                    );
                }
                for w in s.cache.take_warnings() {
                    println!("  warning: {w}");
                }
            }
            Err(e) => {
                eprintln!("umbara-cli: {e}");
                return 1;
            }
        },
        AssetKind::Texture => {
            if let Some(img) = s.cache.image(&s.db, &guid) {
                println!("  {} × {} pixels", img.width, img.height);
            }
            if a.texture.frames() > 1 {
                println!(
                    "  sprite sheet: {} × {} frames ({guid}#f0 to #f{})",
                    a.texture.columns,
                    a.texture.rows,
                    a.texture.frames() - 1
                );
            }
        }
        AssetKind::AnimationClip => {
            let clip = std::fs::read_to_string(&a.path)
                .map_err(|e| e.to_string())
                .and_then(|t| umbara_scene::animation::AnimationClip::from_ron(&t));
            match clip {
                Ok(c) => println!(
                    "  {:.2} s, {} tracks, {} events",
                    c.length(),
                    c.tracks.len(),
                    c.events.len()
                ),
                Err(e) => println!("  can't be read: {e}"),
            }
        }
        _ => {}
    }
    0
}

/// A new scene as the editor makes one (a camera, a sun, the ground, a cube and the
/// post-processing volume, its profile the project's first), at a path under `Assets/`.
pub fn new_scene(all: &[String]) -> i32 {
    let Ok(args) = Args::parse(all, &["force"]) else {
        return 2;
    };
    let Ok(s) = open_first(&args, "new-scene <project> <path.uscene> [--force]") else {
        return 2;
    };
    let Some(name) = args.positional.get(1) else {
        eprintln!("usage: umbara-cli new-scene <project> <path.uscene> [--force]");
        return 2;
    };
    let name = if name.ends_with(".uscene") {
        name.clone()
    } else {
        format!("{name}.uscene")
    };
    let path = if std::path::Path::new(&name).is_absolute() {
        std::path::PathBuf::from(&name)
    } else if name.starts_with("Assets/") || name.starts_with("Assets\\") {
        s.root().join(&name)
    } else {
        s.project.assets().join(&name)
    };
    if path.exists() && !args.flag("force") {
        eprintln!(
            "umbara-cli: {} exists (--force writes over it)",
            s.rel(&path)
        );
        return 1;
    }
    let stem = path
        .file_stem()
        .map_or_else(|| "Scene".to_owned(), |n| n.to_string_lossy().into_owned());
    let mut scene = umbara_scene::Scene::default_3d(&stem);
    if let (Some(v), Some(profile)) = (
        scene.find("Post Process Volume"),
        s.db.of_kind(AssetKind::PostProfile).next(),
    ) {
        scene.insert(
            v,
            umbara_scene::components::Volume {
                profile: umbara_scene::components::PostProfileRef::new(profile.guid.clone()),
                ..Default::default()
            },
        );
    }
    let text = match scene.to_ron() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 1;
        }
    };
    // Over an existing scene: its .meta (its GUID) stays, so what names it still does.
    let written = if path.exists() {
        std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", s.rel(&path)))
    } else {
        umbara_assets::write_new_asset(&path, &text).map(|_| ())
    };
    match written {
        Ok(()) => {
            println!("{}", s.rel(&path));
            0
        }
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}
