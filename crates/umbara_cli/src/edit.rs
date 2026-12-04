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
pub(crate) fn entity(scene: &Scene, name: &str) -> Result<Entity, String> {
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
        let info = umbara_scene::registry::component_named(name)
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

/// Writes the scene's file (whole or not at all).
fn save(s: &Session, scene: &Scene, path: &std::path::Path) -> Result<(), String> {
    let text = scene.to_ron()?;
    umbara_assets::write_atomic(path, text).map_err(|e| format!("{}: {e}", s.rel(path)))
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
    let mut said = format!("placed {} (id {})", scene.name(root), scene.id(root).0);
    // A model saved away from its origin is drawn away from where it's placed: say so.
    if AssetKind::of(&path) == AssetKind::Model
        && let Ok(m) = s.cache.model(&s.db, &guid)
    {
        let off = m.roots_offset();
        let size = m
            .meshes
            .iter()
            .map(|x| (x.data.max - x.data.min).length())
            .fold(0.0_f32, f32::max);
        if off.length() > size.max(1e-3) * 0.5 {
            said.push_str(&format!(
                "\nnote: its top node stands at ({:.2}, {:.2}, {:.2}) from its origin, more \
                 than half its size: `import <project> {asset} --root-at-origin true` puts \
                 it there",
                off.x, off.y, off.z
            ));
        }
    }
    Ok(said)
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

/// `terrain <project> <scene> <entity> [--at X,Y,Z] [--size W,H,L] [--resolution N]
/// [--heightmap FILE] [--splat FILE] [--layers RON] [--height-blend B] [--cliffs C]`
pub fn terrain_cmd(all: &[String]) -> i32 {
    run(all, TERRAIN_USAGE, terrain_op)
}

const TERRAIN_USAGE: &str = "terrain <project> <scene> <entity> [--at X,Y,Z] [--size W,H,L] \
                             [--resolution N] [--heightmap FILE] [--splat FILE] [--layers RON]";

/// A file named on the command line: as it is from here, or else under the project.
fn given_file(s: &Session, name: &str) -> std::path::PathBuf {
    let p = std::path::PathBuf::from(name);
    if p.is_absolute() || p.exists() {
        p
    } else {
        s.root().join(name)
    }
}

/// Ground for the entity (made, at `--at`, if there's none of its name): its Terrain's data
/// made (`Assets/Terrains/<name>.uterrain`) or changed: its size and resolution, its heights
/// from a heightmap, its layers' shares from a splat map (red the first layer… alpha the
/// fourth), its layers.
fn terrain_op(s: &mut Session, scene: &mut Scene, args: &Args) -> Result<String, String> {
    use umbara_scene::components::{Terrain, TerrainDataRef};
    use umbara_scene::terrain::{MAX_LAYERS, TerrainData, TerrainLayer};
    let Some(name) = args.positional.get(2) else {
        return Err(format!("which entity? usage: umbara-cli {TERRAIN_USAGE}"));
    };
    let e = match entity(scene, name) {
        Ok(e) => e,
        Err(_) => scene.spawn(name, None),
    };
    let t = place(args, scene.transform(e))?;
    scene.set_transform(e, t);
    let mut terrain = scene.get::<Terrain>(e).unwrap_or_default();
    // Its data as it is, or new ground.
    let file = (!terrain.data.0.is_empty())
        .then(|| s.db.path(&terrain.data.0).map(std::path::Path::to_owned))
        .flatten();
    let mut data = match &file {
        Some(f) => {
            let bytes = std::fs::read(f).map_err(|e| format!("{}: {e}", s.rel(f)))?;
            TerrainData::from_bytes(&bytes)?
        }
        None => umbara_editor::terrain_tools::default_data(),
    };
    if let Some(r) = args.get("resolution") {
        let r: u32 = r
            .parse()
            .map_err(|_| format!("--resolution: {r:?} isn't a number"))?;
        if !(33..=4097).contains(&r) || !(r - 1).is_power_of_two() {
            return Err(format!(
                "--resolution {r}: a power of two plus one (129, 257, 513, 1025…)"
            ));
        }
        data = data.resized(r);
    }
    if let Some(v) = args.get("size") {
        let size = vec3(v).map_err(|e| format!("--size: {e}"))?;
        if size.min_element() <= 0.0 {
            return Err(format!("--size {v}: width, height and length above 0"));
        }
        data.size = size;
    }
    let mut said = Vec::new();
    if let Some(h) = args.get("heightmap") {
        let path = given_file(s, h);
        let (pixels, w, hh) = umbara_editor::terrain_tools::read_heightmap(&path)?;
        data.set_heightmap(&pixels, w, hh);
        said.push(format!("heights from {h} ({w}x{hh})"));
    }
    if let Some(v) = args.get("splat") {
        let path = given_file(s, v);
        let img = umbara_assets::import::load_image(&path)?;
        let (w, h) = (img.width as usize, img.height as usize);
        if w != h || img.rgba.len() < w * h * 4 {
            return Err(format!("--splat {v}: a square picture ({w}x{h})"));
        }
        data.splat_resolution = w as u32;
        data.splat = img.rgba.as_chunks::<4>().0.to_vec();
        said.push(format!("layers' shares from {v} ({w}x{h})"));
    }
    if let Some(text) = args.get("layers") {
        let text = resolve_paths(s, text)?;
        let layers: Vec<TerrainLayer> =
            ron::from_str(&text).map_err(|e| format!("--layers: {e}"))?;
        if layers.is_empty() || layers.len() > MAX_LAYERS {
            return Err(format!("--layers: 1 to {MAX_LAYERS} layers"));
        }
        data.layers = layers;
    }
    if args.get("height-blend").is_some() {
        data.height_blend = args.number("height-blend", 0.0)?.clamp(0.0, 1.0);
    }
    if args.get("cliffs").is_some() {
        data.cliffs = args.number("cliffs", 0.0)?.clamp(0.0, 1.0);
    }
    // Written over its file (its GUID kept), or a new one named after the entity.
    let (path, guid) = match file {
        Some(f) => {
            s.write(&f, data.to_bytes())?;
            (f, terrain.data.0.clone())
        }
        None => {
            let f = umbara_editor::terrain_tools::new_data_path(&s.project.assets(), name);
            let guid = s.write_new_asset(&f, data.to_bytes())?;
            (f, guid)
        }
    };
    s.db.refresh();
    terrain.data = TerrainDataRef::new(guid);
    scene.insert(e, terrain);
    let names: Vec<&str> = data.layers.iter().map(|l| l.name.as_str()).collect();
    let mut out = format!(
        "{name}: {} ({} x {} m, {} m high, {} heights a side, layers {})",
        s.rel(&path),
        data.size.x,
        data.size.z,
        data.size.y,
        data.resolution,
        names.join(", ")
    );
    for x in said {
        out.push_str("; ");
        out.push_str(&x);
    }
    Ok(out)
}

/// `scene <project> <scene> [--lighting RON] [--realtime-gi RON]`: the scene's own
/// settings, the fields named changed and the rest kept (`--lighting '(sky: Hdri, hdri:
/// "path:Sky.hdr")'`, `--realtime-gi '(enabled: false)'`).
pub fn scene_cmd(all: &[String]) -> i32 {
    run(
        all,
        "scene <project> <scene> [--lighting RON] [--realtime-gi RON]",
        scene_op,
    )
}

fn scene_op(s: &mut Session, scene: &mut Scene, args: &Args) -> Result<String, String> {
    let mut said = Vec::new();
    if let Some(text) = args.get("lighting") {
        let text = resolve_paths(s, text)?;
        let given: umbara_scene::settings::Lighting =
            ron::from_str(&text).map_err(|e| format!("--lighting: {e}"))?;
        said.extend(apply_named(
            "--lighting",
            &text,
            &given,
            &mut scene.settings.lighting,
        )?);
    }
    if let Some(text) = args.get("realtime-gi") {
        let given: umbara_scene::settings::RealtimeGiSettings =
            ron::from_str(text).map_err(|e| format!("--realtime-gi: {e}"))?;
        said.extend(
            apply_named(
                "--realtime-gi",
                text,
                &given,
                &mut scene.settings.realtime_gi,
            )?
            .into_iter()
            .map(|n| format!("realtime_gi.{n}")),
        );
    }
    if said.is_empty() {
        return Err("nothing to change (--lighting RON, --realtime-gi RON)".to_owned());
    }
    Ok(format!("changed {}", said.join(", ")))
}

/// The fields `text` names (RON: `(field: value, …)`, read as `given`) set in `to` from
/// `given`, the others keeping their values; their names.
fn apply_named(
    flag: &str,
    text: &str,
    given: &dyn bevy_reflect::structs::Struct,
    to: &mut dyn bevy_reflect::structs::Struct,
) -> Result<Vec<String>, String> {
    let named: Vec<String> = match ron::from_str::<ron::Value>(text) {
        Ok(ron::Value::Map(m)) => m
            .keys()
            .filter_map(|k| match k {
                ron::Value::String(n) => Some(n.clone()),
                _ => None,
            })
            .collect(),
        _ => return Err(format!("{flag}: (field: value, …) expected")),
    };
    for n in &named {
        let (Some(from), Some(field)) = (given.field(n), to.field_mut(n)) else {
            return Err(format!("{flag}: no field {n:?}"));
        };
        field
            .try_apply(from.as_partial_reflect())
            .map_err(|e| format!("{flag}: {n}: {e}"))?;
    }
    Ok(named)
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
    let guid = s.write_new_asset(&path, text)?;
    s.db.refresh();
    if s.db.guid(&path) != Some(guid.as_str()) {
        return Err(format!("Assets/{rel} wasn't taken as an asset"));
    }
    umbara_scene::prefab::link(scene, &guid, root, &map);
    Ok(format!(
        "made Assets/{rel} ({guid}) of {}",
        scene.name(root)
    ))
}

/// `batch <project> <scene> [FILE]`: many changes to one scene, read and saved once. Each
/// line of FILE (or of the input, without one or with `-`) is a `place`, `spawn`, `set`,
/// `scene`, `terrain` or `prefab` without its project and scene, quoted as a shell would ('…'
/// as it is, "…" with \" and \\). Blank lines and `#` comments are skipped. If one fails,
/// nothing is saved, and the files lines before it wrote are put back.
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
    let done = apply_lines(s, &mut scene, project, scene_name, &text, true).and_then(|said| {
        s.record_overrides(&mut scene);
        save(s, &scene, &path)?;
        Ok(said)
    });
    let mut said = done.inspect_err(|_| s.undo_writes())?;
    said.push(format!("saved {} ({} changes)", s.rel(&path), said.len()));
    Ok(said)
}

type Op = fn(&mut Session, &mut Scene, &Args) -> Result<String, String>;

/// Batch lines (`place`, `spawn`, `set`, `scene`, and `prefab` and `terrain` when `files`:
/// they write files of their own) applied to `scene` in memory: what each did. Blank lines and
/// `#` comments are skipped.
pub fn apply_lines(
    s: &mut Session,
    scene: &mut Scene,
    project: &str,
    scene_name: &str,
    text: &str,
    files: bool,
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
            "terrain" if files => terrain_op,
            "prefab" if files => prefab_op,
            "terrain" | "prefab" => {
                return Err(at(format!(
                    "{} writes a file of its own: not in a copy of the scene (use batch)",
                    words[0]
                )));
            }
            other => {
                let known = if files {
                    "place, spawn, set, scene, terrain or prefab"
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
pub(crate) fn split_words(line: &str) -> Result<Vec<String>, String> {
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
            let said = f(&mut s, &mut scene, &args).and_then(|said| {
                // What it changed in instances: kept when their prefab or model changes.
                s.record_overrides(&mut scene);
                save(&s, &scene, &path)?;
                Ok(said)
            });
            // Failed: the files it wrote besides the scene put back.
            said.inspect_err(|_| s.undo_writes())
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
/// which, and (all of them) why those that couldn't be were left as they are: one broken
/// scene doesn't stop the others.
pub fn sync_scenes(
    s: &mut Session,
    only: Option<&str>,
) -> Result<(Vec<String>, Vec<String>), String> {
    let paths: Vec<std::path::PathBuf> = match only {
        Some(name) => vec![s.scene_path(Some(name))?],
        None => {
            s.db.of_kind(AssetKind::Scene)
                .map(|a| a.path.clone())
                .collect()
        }
    };
    let mut said = Vec::new();
    let mut failed = Vec::new();
    for path in paths {
        let synced = (|| {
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
            Ok::<(), String>(())
        })();
        match synced {
            Err(e) if only.is_none() => failed.push(e),
            r => r?,
        }
    }
    Ok((said, failed))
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
        Ok((said, failed)) => {
            if said.is_empty() && failed.is_empty() {
                println!("the scenes are up to date");
            }
            for line in said {
                println!("{line}");
            }
            for e in &failed {
                eprintln!("umbara-cli: {e}");
            }
            i32::from(!failed.is_empty())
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
            .ok()
            .filter(|s: &f32| s.is_finite() && *s > 0.0)
            .ok_or_else(|| format!("--scale: {v:?} isn't a number above 0"))?;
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
    // Switches: true or false (anything else is a mistake, not false).
    let switch = |name: &str| -> Result<Option<bool>, String> {
        match args.get(name) {
            None => Ok(None),
            Some("true") => Ok(Some(true)),
            Some("false") => Ok(Some(false)),
            Some(v) => Err(format!("--{name}: {v:?} isn't true or false")),
        }
    };
    if let Some(v) = switch("materials")? {
        m.materials = v;
    }
    if let Some(v) = switch("bake-scale")? {
        m.bake_scale = v;
    }
    if let Some(v) = switch("root-at-origin")? {
        m.root_at_origin = v;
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
        if !(clip.start >= 0.0 && clip.end > clip.start) {
            return Err(format!("--clip: {c:?} ends before it starts"));
        }
        m.clips.retain(|x| x.name != clip.name);
        m.clips.push(clip);
    }
    s.db.set_model_import(&guid, m.clone())?;
    let mut out = format!(
        "scale {}, forward {}, normals {:?}, materials {}, bake scale {}, root at origin {}\n",
        m.scale,
        m.forward.label(),
        m.normals,
        m.materials,
        m.bake_scale,
        m.root_at_origin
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
