//! Editing a scene from the command line: placing a model or a prefab, adding an entity with
//! its components, changing or removing an entity's components. Components are written as
//! `dump` prints them (RON; fields left out keep their defaults), and assets can be named
//! by path: `"path:Models/Soldier.glb#m0"` is that model's first mesh, and entities by name:
//! `"entity:Anchor"` (or a `Parent/Child` path) is that entity.

use glam::{Quat, Vec3};
use umbara_assets::AssetKind;
use umbara_scene::components::Transform;
use umbara_scene::registry::ComponentData;
use umbara_scene::{Entity, Scene};

use crate::args::Args;
use crate::session::{Session, open_first};

/// `"path:Folder/File.ext#part"` → `"GUID#part"`, for every such string.
pub fn resolve_paths(s: &Session, text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("\"path:") {
        out.push_str(&rest[..=i]);
        rest = &rest[i + 6..];
        let end = rest
            .find('"')
            .ok_or_else(|| "a \"path:…\" without its closing quote".to_owned())?;
        let (path, part) = rest[..end].split_once('#').unwrap_or((&rest[..end], ""));
        let guid = s
            .asset(path)
            .ok_or_else(|| format!("{path} isn't an asset of the project"))?;
        out.push_str(&guid);
        if !part.is_empty() {
            out.push('#');
            out.push_str(part);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    Ok(out)
}

/// An entity by name, by `Parent/Child` path, or by id.
fn entity(scene: &Scene, name: &str) -> Result<Entity, String> {
    if let Ok(id) = name.parse::<u64>()
        && let Some(e) = scene.entity(umbara_scene::components::EntityId(id))
    {
        return Ok(e);
    }
    if name.contains('/') {
        let mut at: Option<Entity> = None;
        for part in name.split('/') {
            let list = match at {
                Some(p) => scene.children(p),
                None => scene.roots().to_vec(),
            };
            at = Some(
                list.into_iter()
                    .find(|&c| scene.name(c) == part)
                    .ok_or_else(|| format!("no entity {name:?}"))?,
            );
        }
        return at.ok_or_else(|| format!("no entity {name:?}"));
    }
    scene
        .find(name)
        .ok_or_else(|| format!("no entity {name:?}"))
}

/// `"entity:Name"` (or a `Parent/Child` path) → `(ID)`, the entity's id as an entity field
/// holds it, for every such string: a joint's `connected`, a script's `Entity()` field.
pub fn resolve_entities(scene: &Scene, text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("\"entity:") {
        out.push_str(&rest[..i]);
        rest = &rest[i + 8..];
        let end = rest
            .find('"')
            .ok_or_else(|| "an \"entity:…\" without its closing quote".to_owned())?;
        let e = entity(scene, &rest[..end])?;
        out.push_str(&format!("({})", scene.id(e).0));
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn vec3(v: &str) -> Result<Vec3, String> {
    let p: Vec<f32> = v
        .split(',')
        .map(|x| x.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("{v:?} isn't X,Y,Z"))?;
    match p.as_slice() {
        [x, y, z] => Ok(Vec3::new(*x, *y, *z)),
        _ => Err(format!("{v:?} isn't X,Y,Z")),
    }
}

/// `--at`, `--rotation` (degrees) and `--scale` over a transform.
fn place(args: &Args, mut t: Transform) -> Result<Transform, String> {
    if let Some(v) = args.get("at") {
        t.position = vec3(v)?;
    }
    if let Some(v) = args.get("rotation") {
        let r = vec3(v)? * (std::f32::consts::PI / 180.0);
        t.rotation = Quat::from_euler(glam::EulerRot::YXZ, r.y, r.x, r.z);
    }
    if let Some(v) = args.get("scale") {
        t.scale = vec3(v)?;
    }
    Ok(t)
}

/// `--component RON` (repeatable), `--tag`, `--layer`, `--active` onto `e`.
fn apply(s: &Session, scene: &mut Scene, e: Entity, args: &Args) -> Result<(), String> {
    for c in args.all("component") {
        let text = resolve_entities(scene, &resolve_paths(s, c)?)?;
        let data: ComponentData = ron::from_str(&text).map_err(|err| format!("{c}: {err}"))?;
        data.insert(scene.world_mut(), e);
    }
    for name in args.all("remove") {
        let info = umbara_scene::registry::component(name)
            .ok_or_else(|| format!("no component {name:?}"))?;
        info.remove(scene.world_mut(), e);
    }
    if let Some(t) = args.get("tag") {
        scene.set_tag(e, t);
    }
    if let Some(l) = args.get("layer") {
        let n = l
            .parse::<u8>()
            .ok()
            .or_else(|| s.project.tags_and_layers.layer_index(l))
            .ok_or_else(|| {
                format!(
                    "no layer {l:?} (name it in umbara.toml's layers, from 8 on: 0–7 are the                      engine's)"
                )
            })?;
        scene.set_layer(e, n);
    }
    if let Some(a) = args.get("active") {
        scene.set_active(e, a != "false" && a != "0");
    }
    if let Some(f) = args.get("static") {
        scene.set_statics(e, umbara_scene::components::StaticFlags::parse(f)?);
    }
    Ok(())
}

fn save(s: &Session, scene: &Scene, path: &std::path::Path) -> Result<(), String> {
    let text = scene.to_ron()?;
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", s.rel(path)))
}

/// `place <project> <scene> <model|prefab> [--name N] [--parent P] [--at X,Y,Z]
/// [--rotation X,Y,Z] [--scale X,Y,Z] [--component RON]…`
pub fn place_cmd(all: &[String]) -> i32 {
    run(
        all,
        "place <project> <scene> <model|prefab> [--name N] [--at X,Y,Z]",
        place_op,
    )
}

fn place_op(s: &mut Session, scene: &mut Scene, args: &Args) -> Result<String, String> {
    let Some(asset) = args.positional.get(2) else {
        return Err("which model or prefab?".to_owned());
    };
    let guid = s
        .asset(asset)
        .ok_or_else(|| format!("{asset} isn't an asset of the project"))?;
    let path =
        s.db.path(&guid)
            .map(std::path::Path::to_owned)
            .unwrap_or_default();
    let parent = args.get("parent").map(|p| entity(scene, p)).transpose()?;
    let name = args.get("name").map_or_else(
        || {
            path.file_stem()
                .map_or_else(|| "Model".to_owned(), |n| n.to_string_lossy().into_owned())
        },
        str::to_owned,
    );
    // An instance: of the prefab, or of the model (following its file when it changes, as
    // prefab instances do).
    if !matches!(AssetKind::of(&path), AssetKind::Model | AssetKind::Prefab) {
        return Err(format!("{asset} is neither a model nor a prefab"));
    }
    let prefab = s.prefab(&guid)?;
    let root = umbara_scene::prefab::instantiate(scene, &prefab, parent, None)
        .ok_or("there's nothing to place")?;
    scene.set_name(root, &name);
    let t = place(args, scene.transform(root))?;
    scene.set_transform(root, t);
    apply(s, scene, root, args)?;
    Ok(format!(
        "placed {} (id {})",
        scene.name(root),
        scene.id(root).0
    ))
}

/// `spawn <project> <scene> <name> [--parent P] [--at…] [--component RON]…`
pub fn spawn_cmd(all: &[String]) -> i32 {
    run(
        all,
        "spawn <project> <scene> <name> [--parent P] [--component RON]",
        spawn_op,
    )
}

fn spawn_op(s: &mut Session, scene: &mut Scene, args: &Args) -> Result<String, String> {
    let Some(name) = args.positional.get(2) else {
        return Err("the new entity's name?".to_owned());
    };
    let parent = args.get("parent").map(|p| entity(scene, p)).transpose()?;
    let e = scene.spawn(name, parent);
    let t = place(args, scene.transform(e))?;
    scene.set_transform(e, t);
    apply(s, scene, e, args)?;
    Ok(format!("spawned {name} (id {})", scene.id(e).0))
}

/// `set <project> <scene> <entity> [--at…] [--component RON]… [--remove NAME]…
/// [--parent P] [--name N] [--delete]`
pub fn set_cmd(all: &[String]) -> i32 {
    run(
        all,
        "set <project> <scene> <entity> [--component RON] [--remove NAME]",
        set_op,
    )
}

fn set_op(s: &mut Session, scene: &mut Scene, args: &Args) -> Result<String, String> {
    let Some(name) = args.positional.get(2) else {
        return Err("which entity?".to_owned());
    };
    let e = entity(scene, name)?;
    if args.flag("delete") {
        scene.despawn(e);
        return Ok(format!("deleted {name}"));
    }
    if let Some(p) = args.get("parent") {
        let p = if p.is_empty() {
            None
        } else {
            Some(entity(scene, p)?)
        };
        if !scene.set_parent(e, p, None) {
            return Err(format!("{name} can't go under that"));
        }
    }
    if let Some(n) = args.get("name") {
        scene.set_name(e, n);
    }
    let t = place(args, scene.transform(e))?;
    scene.set_transform(e, t);
    apply(s, scene, e, args)?;
    Ok(format!("changed {}", scene.name(e)))
}

/// `scene <project> <scene> [--lighting RON]`: the scene's own settings, the fields named
/// changed and the rest kept (`--lighting '(sky: Hdri, hdri: "path:Sky.hdr")'`).
pub fn scene_cmd(all: &[String]) -> i32 {
    run(all, "scene <project> <scene> [--lighting RON]", scene_op)
}

fn scene_op(s: &mut Session, scene: &mut Scene, args: &Args) -> Result<String, String> {
    use bevy_reflect::structs::Struct;
    let mut said = Vec::new();
    if let Some(text) = args.get("lighting") {
        let text = resolve_paths(s, text)?;
        let given: umbara_scene::settings::Lighting =
            ron::from_str(&text).map_err(|e| format!("--lighting: {e}"))?;
        // The fields it names (the others keep their values).
        let named: Vec<String> = match ron::from_str::<ron::Value>(&text) {
            Ok(ron::Value::Map(m)) => m
                .keys()
                .filter_map(|k| match k {
                    ron::Value::String(n) => Some(n.clone()),
                    _ => None,
                })
                .collect(),
            _ => return Err("--lighting: (field: value, …) expected".to_owned()),
        };
        let lighting = &mut scene.settings.lighting;
        for n in named {
            let (Some(from), Some(to)) = (given.field(&n), lighting.field_mut(&n)) else {
                return Err(format!("--lighting: no field {n:?}"));
            };
            to.try_apply(from.as_partial_reflect())
                .map_err(|e| format!("--lighting: {n}: {e}"))?;
            said.push(n);
        }
    }
    if said.is_empty() {
        return Err("nothing to change (--lighting RON)".to_owned());
    }
    Ok(format!("changed {}", said.join(", ")))
}

/// `prefab <project> <scene> <entity> [--path Folder/Name.uprefab]`: a prefab made of the
/// entity and what's under it (under Assets/, by its name if no path), the entity becoming
/// its instance, as the editor's Create Prefab does.
pub fn prefab_cmd(all: &[String]) -> i32 {
    run(
        all,
        "prefab <project> <scene> <entity> [--path Folder/Name.uprefab]",
        prefab_op,
    )
}

fn prefab_op(s: &mut Session, scene: &mut Scene, args: &Args) -> Result<String, String> {
    let Some(name) = args.positional.get(2) else {
        return Err("which entity?".to_owned());
    };
    let root = entity(scene, name)?;
    let rel = args
        .get("path")
        .map_or_else(|| format!("{}.uprefab", scene.name(root)), str::to_owned);
    let rel = rel.trim_start_matches("Assets/").to_owned();
    if AssetKind::of(std::path::Path::new(&rel)) != AssetKind::Prefab {
        return Err(format!("{rel}: a prefab's file ends in .uprefab"));
    }
    let path = s.project.assets().join(&rel);
    if path.exists() {
        return Err(format!("Assets/{rel} is there already"));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let (data, map) = umbara_scene::prefab::make(scene, root);
    let text = umbara_scene::data_to_ron(&data)?;
    std::fs::write(&path, text).map_err(|e| format!("Assets/{rel}: {e}"))?;
    s.db.refresh();
    let guid =
        s.db.guid(&path)
            .map(str::to_owned)
            .ok_or_else(|| format!("Assets/{rel} wasn't taken as an asset"))?;
    umbara_scene::prefab::link(scene, &guid, root, &map);
    Ok(format!(
        "made Assets/{rel} ({guid}) of {}",
        scene.name(root)
    ))
}

/// `batch <project> <scene> [FILE]`: many changes to one scene, read and saved once. Each
/// line of FILE (or of the input, without one or with `-`) is a `place`, `spawn`, `set`,
/// `scene` or `prefab` without its project and scene, quoted as a shell would ('…' as it is,
/// "…" with \" and \\). Blank lines and `#` comments are skipped. If one fails, nothing is
/// saved.
pub fn batch_cmd(all: &[String]) -> i32 {
    let args = match Args::parse(all, &[]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match open_first(&args, "batch <project> <scene> [FILE]") {
        Ok(s) => s,
        Err(c) => return c,
    };
    match batch(&mut s, &args) {
        Ok(said) => {
            for l in said {
                println!("{l}");
            }
            0
        }
        Err(e) => {
            eprintln!("umbara-cli: {e} (nothing saved)");
            1
        }
    }
}

fn batch(s: &mut Session, args: &Args) -> Result<Vec<String>, String> {
    let (Some(project), Some(scene_name)) = (args.positional.first(), args.positional.get(1))
    else {
        return Err("batch <project> <scene> [FILE]".to_owned());
    };
    let text = match args.positional.get(2).map(String::as_str) {
        None | Some("-") => {
            let mut t = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut t)
                .map_err(|e| format!("the input: {e}"))?;
            t
        }
        Some(f) => std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?,
    };
    let path = s.scene_path(Some(scene_name))?;
    let mut scene = s.load_scene(&path)?;
    let mut said = apply_lines(s, &mut scene, project, scene_name, &text, true)?;
    s.record_overrides(&mut scene);
    save(s, &scene, &path)?;
    said.push(format!("saved {} ({} changes)", s.rel(&path), said.len()));
    Ok(said)
}

type Op = fn(&mut Session, &mut Scene, &Args) -> Result<String, String>;

/// Batch lines (`place`, `spawn`, `set`, `scene`, and `prefab` when `prefabs`: it writes a
/// file) applied to `scene` in memory: what each did. Blank lines and `#` comments are
/// skipped.
pub fn apply_lines(
    s: &mut Session,
    scene: &mut Scene,
    project: &str,
    scene_name: &str,
    text: &str,
    prefabs: bool,
) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = |e: String| format!("line {}: {e}", n + 1);
        let words = split_words(line).map_err(at)?;
        let op: Op = match words[0].as_str() {
            "place" => place_op,
            "spawn" => spawn_op,
            "set" => set_op,
            "scene" => scene_op,
            "prefab" if prefabs => prefab_op,
            other => {
                let known = if prefabs {
                    "place, spawn, set, scene or prefab"
                } else {
                    "place, spawn, set or scene"
                };
                return Err(at(format!("{other:?} isn't {known}")));
            }
        };
        let mut full = vec![project.to_owned(), scene_name.to_owned()];
        full.extend(words[1..].iter().cloned());
        let op_args = Args::parse(&full, &["delete"]).map_err(at)?;
        said.push(op(s, scene, &op_args).map_err(at)?);
    }
    Ok(said)
}

/// A line's words, quoted as a shell would: '…' as it is, "…" with \" and \\ inside.
fn split_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(x) => word.push(x),
                        None => return Err("a ' without its closing one".to_owned()),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(x @ ('"' | '\\')) => word.push(x),
                            Some(x) => {
                                word.push('\\');
                                word.push(x);
                            }
                            None => return Err("a \" without its closing one".to_owned()),
                        },
                        Some(x) => word.push(x),
                        None => return Err("a \" without its closing one".to_owned()),
                    }
                }
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        words.push(word);
    }
    if words.is_empty() {
        return Err("an empty line".to_owned());
    }
    Ok(words)
}

/// Opens the scene (the second argument), lets `f` change it, saves it.
fn run(all: &[String], usage: &str, f: Op) -> i32 {
    let args = match Args::parse(all, &["delete"]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match open_first(&args, usage) {
        Ok(s) => s,
        Err(c) => return c,
    };
    let result = s
        .scene_path(args.positional.get(1).map(String::as_str))
        .and_then(|path| {
            let mut scene = s.load_scene(&path)?;
            let said = f(&mut s, &mut scene, &args)?;
            // What it changed in instances: kept when their prefab or model changes.
            s.record_overrides(&mut scene);
            save(&s, &scene, &path)?;
            Ok(said)
        });
    match result {
        Ok(said) => {
            println!("{said}");
            0
        }
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}

/// Brings the scenes' prefab and model instances up to date with their files (keeping what
/// they change) and saves the scenes that changed: `only` that one, or all of them. Says
/// which.
pub fn sync_scenes(s: &mut Session, only: Option<&str>) -> Result<Vec<String>, String> {
    let paths: Vec<std::path::PathBuf> = match only {
        Some(name) => vec![s.scene_path(Some(name))?],
        None => {
            s.db.of_kind(AssetKind::Scene)
                .map(|a| a.path.clone())
                .collect()
        }
    };
    let mut said = Vec::new();
    for path in paths {
        let before =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", s.rel(&path)))?;
        let scene = s.load_scene(&path)?;
        let after = scene.to_ron()?;
        // Compared as data: the same scene written again isn't a change.
        let same = Scene::from_ron("a", &before)
            .ok()
            .and_then(|b| b.to_ron().ok())
            .is_some_and(|b| b == after);
        if !same {
            save(s, &scene, &path)?;
            said.push(format!("updated {}", s.rel(&path)));
        }
    }
    Ok(said)
}

/// `sync <project> [scene]`
pub fn sync_cmd(all: &[String]) -> i32 {
    let args = match Args::parse(all, &[]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match open_first(&args, "sync <project> [scene]") {
        Ok(s) => s,
        Err(c) => return c,
    };
    match sync_scenes(&mut s, args.positional.get(1).map(String::as_str)) {
        Ok(said) => {
            if said.is_empty() {
                println!("the scenes are up to date");
            }
            for line in said {
                println!("{line}");
            }
            0
        }
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}

/// `import <project> <model> [--scale S] [--forward -Z|+Z|+X|-X] [--normals import|smooth|flat]
/// [--materials true|false] [--hide PATH]... [--show PATH]... [--clip NAME=SOURCE:START-END]...
/// [--no-clips]`: a model's import settings changed (kept in its .meta); prints them.
pub fn import_cmd(all: &[String]) -> i32 {
    let args = match Args::parse(all, &["no-clips"]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match open_first(
        &args,
        "import <project> <model> [--forward +Z] [--hide PATH] [--material NAME=MATERIAL]",
    ) {
        Ok(s) => s,
        Err(c) => return c,
    };
    match import(&mut s, &args) {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}

fn import(s: &mut Session, args: &Args) -> Result<String, String> {
    use umbara_assets::{ModelClip, ModelForward, NormalsImport};
    let name = args.positional.get(1).ok_or("which model?")?;
    let guid = s
        .asset(name)
        .ok_or_else(|| format!("{name} isn't an asset of the project"))?;
    let a = s.db.get(&guid).ok_or("no such asset")?;
    if a.kind != AssetKind::Model {
        return Err(format!("{name} isn't a model"));
    }
    let mut m = a.model.clone();
    if let Some(v) = args.get("scale") {
        m.scale = v
            .parse()
            .map_err(|_| format!("--scale: {v:?} isn't a number"))?;
    }
    if let Some(v) = args.get("forward") {
        m.forward = match v {
            "-Z" | "-z" => ModelForward::NegZ,
            "+Z" | "+z" | "Z" | "z" => ModelForward::PosZ,
            "+X" | "+x" | "X" | "x" => ModelForward::PosX,
            "-X" | "-x" => ModelForward::NegX,
            _ => return Err(format!("--forward: {v:?} isn't -Z, +Z, +X or -X")),
        };
    }
    if let Some(v) = args.get("normals") {
        m.normals = match v {
            "import" => NormalsImport::Import,
            "smooth" => NormalsImport::Smooth,
            "flat" => NormalsImport::Flat,
            _ => return Err(format!("--normals: {v:?} isn't import, smooth or flat")),
        };
    }
    if let Some(v) = args.get("materials") {
        m.materials = v == "true";
    }
    if let Some(v) = args.get("bake-scale") {
        m.bake_scale = v == "true";
    }
    for p in args.all("hide") {
        if !m.hidden.contains(p) {
            m.hidden.push(p.clone());
        }
    }
    for p in args.all("show") {
        m.hidden.retain(|h| h != p);
    }
    if args.flag("no-clips") {
        m.clips.clear();
    }
    for v in args.all("material") {
        let (from, to) = v
            .split_once('=')
            .ok_or_else(|| format!("--material: {v:?} isn't NAME=MATERIAL"))?;
        if to.is_empty() {
            m.remap.remove(from);
        } else {
            let g = s
                .asset(to)
                .ok_or_else(|| format!("--material: {to} isn't an asset of the project"))?;
            if s.db.get(&g).map(|a| a.kind) != Some(AssetKind::Material) {
                return Err(format!("--material: {to} isn't a material"));
            }
            m.remap.insert(from.to_owned(), g);
        }
    }
    for c in args.all("clip") {
        let bad = || format!("--clip: {c:?} isn't NAME=SOURCE:START-END");
        let (name, rest) = c.split_once('=').ok_or_else(bad)?;
        let (source, range) = rest.rsplit_once(':').ok_or_else(bad)?;
        let (a, b) = range.split_once('-').ok_or_else(bad)?;
        let clip = ModelClip {
            name: name.to_owned(),
            source: source.to_owned(),
            start: a.parse().map_err(|_| bad())?,
            end: b.parse().map_err(|_| bad())?,
        };
        m.clips.retain(|x| x.name != clip.name);
        m.clips.push(clip);
    }
    s.db.set_model_import(&guid, m.clone())?;
    let mut out = format!(
        "scale {}, forward {}, normals {:?}, materials {}, bake scale {}\n",
        m.scale,
        m.forward.label(),
        m.normals,
        m.materials,
        m.bake_scale
    );
    for h in &m.hidden {
        out.push_str(&format!("hidden {h}\n"));
    }
    for c in &m.clips {
        out.push_str(&format!(
            "clip {} = {} {}-{} s\n",
            c.name, c.source, c.start, c.end
        ));
    }
    for (from, to) in &m.remap {
        let path = s.db.path(to).map_or_else(|| to.clone(), |p| s.rel(p));
        out.push_str(&format!("material {from} -> {path}\n"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Entities named in a component's RON become their ids: by name, by path; one that
    /// isn't there is an error.
    #[test]
    fn entities_are_named_by_name_or_path() {
        let mut scene = Scene::new("t");
        let rig = scene.spawn("Rig", None);
        let anchor = scene.spawn("Anchor", Some(rig));
        let id = scene.id(anchor).0;
        assert_eq!(
            resolve_entities(
                &scene,
                r#"Joint((connected: "entity:Anchor", kind: Hinge))"#
            ),
            Ok(format!("Joint((connected: ({id}), kind: Hinge))"))
        );
        assert_eq!(
            resolve_entities(&scene, r#"Entity(Some("entity:Rig/Anchor"))"#),
            Ok(format!("Entity(Some(({id})))"))
        );
        let made = resolve_entities(&scene, r#"Joint((connected: "entity:Anchor"))"#)
            .and_then(|t| ron::from_str::<ComponentData>(&t).map_err(|e| e.to_string()));
        let Ok(ComponentData::Joint(j)) = made else {
            unreachable!("{made:?}")
        };
        assert_eq!(j.connected.0, id);
        assert!(resolve_entities(&scene, r#""entity:Nobody""#).is_err());
        assert_eq!(resolve_entities(&scene, "(a: 1)"), Ok("(a: 1)".to_owned()));
    }
}
