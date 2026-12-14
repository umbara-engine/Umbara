//! Changing a scene in words: the lines `umbara-cli batch` reads (`place`, `spawn`, `set`,
//! `scene`), applied to a scene in memory. The command line runs them on a scene's file; the
//! editor, for an agent connected to it (see `crate::agent_server`), on the open scene as one
//! undoable action. Components are written as `umbara-cli dump` prints them (RON; fields left
//! out keep their defaults), and assets can be named by path: `"path:Models/Soldier.glb#m0"` is
//! that model's first mesh, and entities by name: `"entity:Anchor"` (or a `Parent/Child` path)
//! is that entity.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use glam::{Quat, Vec3};
use umbara_assets::AssetKind;
use umbara_assets::import::ModelData;
use umbara_scene::components::Transform;
use umbara_scene::prefab::Prefab;
use umbara_scene::registry::ComponentData;
use umbara_scene::{Entity, Scene};

/// A command's arguments: positional ones, `--name value` options (repeatable) and flags.
/// Options the command never read (a misspelt one) are reported when it's done with them.
pub struct Args {
    pub positional: Vec<String>,
    options: HashMap<String, Vec<String>>,
    read: RefCell<HashSet<String>>,
}

impl Drop for Args {
    fn drop(&mut self) {
        let read = self.read.borrow();
        let mut unread: Vec<&String> = self.options.keys().filter(|n| !read.contains(*n)).collect();
        unread.sort();
        for n in unread {
            eprintln!("warning: --{n} isn't an option of this command (ignored)");
        }
    }
}

impl Args {
    /// `flags` are the options that take no value.
    pub fn parse(args: &[String], flags: &[&str]) -> Result<Args, String> {
        let mut out = Args {
            positional: Vec::new(),
            options: HashMap::new(),
            read: RefCell::new(HashSet::new()),
        };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let name = a
                .strip_prefix("--")
                .or_else(|| a.strip_prefix('-').filter(|n| n.len() == 1));
            // A flag with a value: `--delete=false` is no flag (it was: any value set it).
            let flag_value = name
                .and_then(|n| n.split_once('='))
                .filter(|(n, _)| flags.contains(n));
            if let Some((n, v)) = flag_value {
                match v.to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" | "on" => {
                        out.options.entry(n.to_owned()).or_default();
                    }
                    "false" | "0" | "no" | "off" => {
                        out.options.remove(n);
                    }
                    _ => return Err(format!("--{n} is on or off: {v:?} is neither")),
                }
                continue;
            }
            match name {
                Some(n) if flags.contains(&n) => {
                    out.options.entry(n.to_owned()).or_default();
                }
                Some(n) => {
                    let (n, v) = match n.split_once('=') {
                        Some((n, v)) => (n.to_owned(), v.to_owned()),
                        None => (
                            n.to_owned(),
                            it.next()
                                .ok_or_else(|| format!("--{n} needs a value"))?
                                .clone(),
                        ),
                    };
                    out.options.entry(n).or_default().push(v);
                }
                None => out.positional.push(a.clone()),
            }
        }
        Ok(out)
    }

    pub fn flag(&self, name: &str) -> bool {
        self.read.borrow_mut().insert(name.to_owned());
        self.options.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.read.borrow_mut().insert(name.to_owned());
        self.options.get(name)?.last().map(String::as_str)
    }

    pub fn all(&self, name: &str) -> &[String] {
        self.read.borrow_mut().insert(name.to_owned());
        self.options.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn number(&self, name: &str, default: f32) -> Result<f32, String> {
        match self.get(name) {
            Some(v) => v
                .parse()
                .map_err(|_| format!("--{name}: {v:?} isn't a number")),
            None => Ok(default),
        }
    }

    /// Every `--size WxH` (several, or `WxH,WxH`); `default` without one.
    pub fn sizes(&self, default: [u32; 2]) -> Result<Vec<[u32; 2]>, String> {
        let mut out = Vec::new();
        for v in self.all("size") {
            for one in v.split(',').map(str::trim).filter(|x| !x.is_empty()) {
                let (w, h) = one
                    .split_once(['x', 'X'])
                    .ok_or_else(|| format!("--size: {one:?} isn't WxH"))?;
                let n = |s: &str| {
                    s.trim()
                        .parse::<u32>()
                        .map_err(|_| format!("--size: {one:?} isn't WxH"))
                };
                out.push([n(w)?.max(1), n(h)?.max(1)]);
            }
        }
        if out.is_empty() {
            out.push(default);
        }
        Ok(out)
    }
}

/// What the lines need of the project they're in: its assets (by name), its prefabs and models
/// (to place them), its layers' names. The command line's project and the editor's both answer.
pub trait EditSource {
    /// The GUID of the asset a name stands for: a GUID, or a path (under the project or its
    /// `Assets/`).
    fn asset(&self, name: &str) -> Option<String>;
    /// Where an asset's file is.
    fn asset_path(&self, guid: &str) -> Option<PathBuf>;
    /// A prefab by GUID: a prefab file's, or a model's (what placing it makes).
    fn prefab(&mut self, guid: &str) -> Result<Rc<Prefab>, String>;
    /// A model, imported.
    fn model(&mut self, guid: &str) -> Option<Arc<ModelData>>;
    /// A layer's number by its name (umbara.toml's layers).
    fn layer(&self, name: &str) -> Option<u8>;
}

/// A line's change: what it did, said in a line.
pub type Op<S> = fn(&mut S, &mut Scene, &Args) -> Result<String, String>;

/// The lines that write files of their own (a terrain's data, a prefab): only
/// `umbara-cli batch` runs them, not a change to a scene in memory.
pub const FILE_OPS: [&str; 2] = ["terrain", "prefab"];

/// `"path:Folder/File.ext#part"` → `"GUID#part"`, for every such string.
pub fn resolve_paths(s: &impl EditSource, text: &str) -> Result<String, String> {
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
pub fn entity(scene: &Scene, name: &str) -> Result<Entity, String> {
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

/// `X,Y,Z`.
pub fn vec3(v: &str) -> Result<Vec3, String> {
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
pub fn place(args: &Args, mut t: Transform) -> Result<Transform, String> {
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
fn apply(s: &impl EditSource, scene: &mut Scene, e: Entity, args: &Args) -> Result<(), String> {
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
        let n = l.parse::<u8>().ok().or_else(|| s.layer(l)).ok_or_else(|| {
            format!(
                "no layer {l:?} (name it in umbara.toml's layers, from 8 on: 0–7 are the \
                 engine's)"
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

/// `place <model|prefab> [--name N] [--parent P] [--at X,Y,Z] [--rotation X,Y,Z]
/// [--scale X,Y,Z] [--component RON]…`: an instance of a model or a prefab.
pub fn place_op<S: EditSource>(
    s: &mut S,
    scene: &mut Scene,
    args: &Args,
) -> Result<String, String> {
    let Some(asset) = args.positional.get(2) else {
        return Err("which model or prefab?".to_owned());
    };
    let guid = s
        .asset(asset)
        .ok_or_else(|| format!("{asset} isn't an asset of the project"))?;
    let path = s.asset_path(&guid).unwrap_or_default();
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
        && let Some(m) = s.model(&guid)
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

/// `spawn <name> [--parent P] [--at…] [--component RON]…`: a new entity.
pub fn spawn_op<S: EditSource>(
    s: &mut S,
    scene: &mut Scene,
    args: &Args,
) -> Result<String, String> {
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

/// `set <entity> [--at…] [--component RON]… [--remove NAME]… [--parent P] [--name N]
/// [--delete]`: an entity changed.
pub fn set_op<S: EditSource>(s: &mut S, scene: &mut Scene, args: &Args) -> Result<String, String> {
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

/// `scene [--lighting RON] [--realtime-gi RON]`: the scene's own settings, the fields named
/// changed and the rest kept (`--lighting '(sky: Hdri, hdri: "path:Sky.hdr")'`,
/// `--realtime-gi '(enabled: false)'`).
pub fn scene_op<S: EditSource>(
    s: &mut S,
    scene: &mut Scene,
    args: &Args,
) -> Result<String, String> {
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

/// Batch lines (`place`, `spawn`, `set`, `scene`, and the ones `file_op` knows: they write
/// files of their own) applied to `scene` in memory: what each did. Blank lines and `#`
/// comments are skipped. `project` and `scene_name` stand first in each line's arguments, as
/// on the command line.
pub fn apply_lines<S: EditSource>(
    s: &mut S,
    scene: &mut Scene,
    project: &str,
    scene_name: &str,
    text: &str,
    file_op: &dyn Fn(&str) -> Option<Op<S>>,
) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = |e: String| format!("line {}: {e}", n + 1);
        let words = split_words(line).map_err(at)?;
        let word = words[0].as_str();
        let op: Op<S> = match word {
            "place" => place_op,
            "spawn" => spawn_op,
            "set" => set_op,
            "scene" => scene_op,
            other => match file_op(other) {
                Some(op) => op,
                None if FILE_OPS.contains(&other) => {
                    return Err(at(format!(
                        "{other} writes a file of its own: not in a change to a scene in \
                         memory (umbara-cli batch runs it)"
                    )));
                }
                None => {
                    return Err(at(format!(
                        "{other:?} isn't place, spawn, set or scene{}",
                        if FILE_OPS.iter().any(|f| file_op(f).is_some()) {
                            " (or terrain or prefab)"
                        } else {
                            ""
                        }
                    )));
                }
            },
        };
        let mut full = vec![project.to_owned(), scene_name.to_owned()];
        full.extend(words[1..].iter().cloned());
        let op_args = Args::parse(&full, &["delete"]).map_err(at)?;
        said.push(op(s, scene, &op_args).map_err(at)?);
    }
    Ok(said)
}

/// No lines that write files (a change to a scene in memory): for [`apply_lines`].
pub fn no_file_ops<S>(_: &str) -> Option<Op<S>> {
    None
}

/// A line's words, quoted as a shell would: '…' as it is, "…" with \" and \\ inside.
pub fn split_words(line: &str) -> Result<Vec<String>, String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A flag given a value is on or off by it: `--delete=false` doesn't delete (any value
    /// turned it on); another value is an error. Options are read as given.
    #[test]
    fn flags_given_values_are_on_or_off() {
        let parse = |a: &[&str]| {
            let a: Vec<String> = a.iter().map(|s| (*s).to_owned()).collect();
            Args::parse(&a, &["delete"])
        };
        let on = |a: &[&str]| parse(a).map(|a| a.flag("delete"));
        assert_eq!(on(&["--delete"]), Ok(true));
        assert_eq!(on(&["--delete=true"]), Ok(true));
        assert_eq!(on(&["--delete=false"]), Ok(false));
        assert_eq!(on(&["--delete", "--delete=0"]), Ok(false));
        assert_eq!(on(&[]), Ok(false));
        assert!(on(&["--delete=maybe"]).is_err());
        let Ok(a) = parse(&["x", "--name=Bob", "--size", "2x3"]) else {
            unreachable!()
        };
        assert_eq!(a.positional, ["x"]);
        assert_eq!(a.get("name"), Some("Bob"));
        assert_eq!(a.get("size"), Some("2x3"));
        assert!(!a.flag("delete"));
    }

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

    /// A project of no assets: enough for lines that name none.
    struct Bare;

    impl EditSource for Bare {
        fn asset(&self, _: &str) -> Option<String> {
            None
        }
        fn asset_path(&self, _: &str) -> Option<PathBuf> {
            None
        }
        fn prefab(&mut self, guid: &str) -> Result<Rc<Prefab>, String> {
            Err(format!("no prefab {guid}"))
        }
        fn model(&mut self, _: &str) -> Option<Arc<ModelData>> {
            None
        }
        fn layer(&self, name: &str) -> Option<u8> {
            (name == "Water").then_some(4)
        }
    }

    /// Lines spawn and change entities, quoted as a shell would; the lines that write files
    /// are refused in memory, and a mistake names its line.
    #[test]
    fn lines_change_a_scene_in_memory() {
        let mut scene = Scene::new("t");
        let text = "# a lamp\n\
                    spawn Lamp --at 1,2,3 --layer Water\n\
                    \n\
                    set Lamp --name 'Desk Lamp' --component \"Light((intensity: 3.5))\"\n";
        let said = apply_lines(&mut Bare, &mut scene, ".", "t", text, &no_file_ops);
        let Ok(said) = said else {
            unreachable!("{said:?}")
        };
        assert_eq!(said.len(), 2);
        let Some(lamp) = scene.find("Desk Lamp") else {
            unreachable!("renamed")
        };
        assert_eq!(scene.transform(lamp).position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(scene.layer(lamp), 4);
        assert!(scene.has::<umbara_scene::components::Light>(lamp));
        let e = apply_lines(
            &mut Bare,
            &mut scene,
            ".",
            "t",
            "spawn A\nterrain G",
            &no_file_ops,
        );
        assert!(
            e.as_ref().is_err_and(|e| e.starts_with("line 2: terrain")),
            "{e:?}"
        );
        let e = apply_lines(&mut Bare, &mut scene, ".", "t", "jump Lamp", &no_file_ops);
        assert!(e.is_err_and(|e| e.contains("isn't place, spawn, set or scene")));
    }
}
