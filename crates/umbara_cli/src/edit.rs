//! Editing a scene from the command line: placing a model or a prefab, adding an entity with
//! its components, changing or removing an entity's components. Components are written as
//! `dump` prints them (RON; fields left out keep their defaults), and assets can be named
//! by path: `"path:Models/Soldier.glb#m0"` is that model's first mesh, and entities by name:
//! `"entity:Anchor"` (or a `Parent/Child` path) is that entity.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use umbara_assets::AssetKind;
use umbara_assets::import::ModelData;
use umbara_editor::scene_edit::{
    self, EditSource, Op, place, place_op, resolve_paths, scene_op, set_op, spawn_op, vec3,
};
use umbara_scene::Scene;
use umbara_scene::prefab::Prefab;

use crate::args::Args;
use crate::session::{Session, open_first};

pub use umbara_editor::scene_edit::{entity, split_words};

/// The command line's project, as the lines see it.
impl EditSource for Session {
    fn asset(&self, name: &str) -> Option<String> {
        Session::asset(self, name)
    }

    fn asset_path(&self, guid: &str) -> Option<PathBuf> {
        self.db.path(guid).map(std::path::Path::to_owned)
    }

    fn prefab(&mut self, guid: &str) -> Result<Rc<Prefab>, String> {
        Session::prefab(self, guid)
    }

    fn model(&mut self, guid: &str) -> Option<Arc<ModelData>> {
        self.cache.model(&self.db, guid).ok()
    }

    fn layer(&self, name: &str) -> Option<u8> {
        self.project.tags_and_layers.layer_index(name)
    }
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

/// `spawn <project> <scene> <name> [--parent P] [--at…] [--component RON]…`
pub fn spawn_cmd(all: &[String]) -> i32 {
    run(
        all,
        "spawn <project> <scene> <name> [--parent P] [--component RON]",
        spawn_op,
    )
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
    let done = scene_edit::apply_lines(s, &mut scene, project, scene_name, &text, &file_ops)
        .and_then(|said| {
            s.record_overrides(&mut scene);
            save(s, &scene, &path)?;
            Ok(said)
        });
    let mut said = done.inspect_err(|_| s.undo_writes())?;
    said.push(format!("saved {} ({} changes)", s.rel(&path), said.len()));
    Ok(said)
}

/// The lines of a batch that write files of their own.
fn file_ops(name: &str) -> Option<Op<Session>> {
    match name {
        "terrain" => Some(terrain_op),
        "prefab" => Some(prefab_op),
        _ => None,
    }
}

/// Opens the scene (the second argument), lets `f` change it, saves it.
fn run(all: &[String], usage: &str, f: Op<Session>) -> i32 {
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
