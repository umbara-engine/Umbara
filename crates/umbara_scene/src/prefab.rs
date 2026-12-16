//! Prefabs: entities saved as an asset and placed in scenes as instances.
//!
//! A prefab file (`.uprefab`) holds [`SceneData`], its top entity first. An instance is a copy
//! of it whose entities each carry a [`PrefabLink`] to the entity they come from. What an
//! instance changes are its overrides, found by comparing it with the prefab
//! ([`update_overrides`]). [`sync`] brings an instance up to date with its prefab and keeps
//! them, which is how an edited prefab reaches every instance. An instance's place (its top
//! entity's position and rotation) is always its own.
//!
//! **Nested prefabs:** a prefab can hold instances of other prefabs. Their entities keep, in
//! the prefab's file, their link to the prefab they come from; when that one changes,
//! [`sync_nested`] brings the file up to date, and from there every instance in the scenes.
//! **Variants** are prefabs whose top entity is an instance of another prefab (their base):
//! they're made by [`variant`] and follow their base the same way, keeping what they change.

use std::collections::{HashMap, HashSet};

use crate::components::{EntityId, PrefabLink, PrefabRef};
use crate::registry::{self, ComponentData, apply_paths, changed_paths};
use crate::{Entity, Scene, SceneData};

/// A prefab, loaded.
pub struct Prefab {
    pub guid: String,
    pub data: SceneData,
    /// The prefab as a scene, to read its components through reflection.
    template: Scene,
}

impl Prefab {
    pub fn new(guid: impl Into<String>, data: SceneData) -> Prefab {
        let template = Scene::from_data("prefab", &data);
        Prefab {
            guid: guid.into(),
            data,
            template,
        }
    }

    pub fn from_ron(guid: impl Into<String>, text: &str) -> Result<Prefab, String> {
        let data: SceneData = ron::from_str(text).map_err(|e| e.to_string())?;
        Ok(Prefab::new(guid, data))
    }

    /// Its top entity's name.
    pub fn name(&self) -> String {
        self.data
            .entities
            .first()
            .map(|e| e.name.clone())
            .unwrap_or_default()
    }

    /// The prefab as a scene.
    pub fn template(&self) -> &Scene {
        &self.template
    }
}

fn link_of(scene: &Scene, e: Entity) -> Option<PrefabLink> {
    scene.get::<PrefabLink>(e)
}

/// The prefab data for `root` and everything under it: ids from 1, `root` at the top. Whole
/// instances of other prefabs inside it stay linked to them (nested prefabs); parts of one
/// whose top is outside are copied as plain entities. Also says which id each entity got, for
/// [`link`].
pub fn make(scene: &Scene, root: Entity) -> (SceneData, Vec<(Entity, EntityId)>) {
    let tree = scene.subtree(root);
    let inside: HashSet<Entity> = tree.iter().copied().collect();
    let ids: Vec<(Entity, EntityId)> = tree
        .iter()
        .enumerate()
        .map(|(i, &e)| (e, EntityId(i as u64 + 1)))
        .collect();
    let to_new: HashMap<EntityId, EntityId> =
        ids.iter().map(|&(e, new)| (scene.id(e), new)).collect();
    let entities = tree
        .iter()
        .map(|&e| {
            let mut ed = scene.entity_data(e);
            ed.id = to_new.get(&ed.id).copied().unwrap_or(ed.id);
            ed.parent = if e == root {
                None
            } else {
                ed.parent.and_then(|p| to_new.get(&p).copied())
            };
            let nested = link_of(scene, e)
                .filter(|_| instance_root(scene, e).is_some_and(|r| inside.contains(&r)));
            strip(&mut ed.components, &to_new);
            if let Some(l) = nested {
                ed.components.push(ComponentData::PrefabLink(l));
            }
            ed
        })
        .collect();
    (
        SceneData {
            entities,
            settings: Default::default(),
        },
        ids,
    )
}

/// The same entities with ids made from their paths (their names from the top, `/`-joined):
/// an entity keeps its id when what's around it changes, as a model's nodes do when the
/// model is made again from an edited file. Its instances' overrides then stay where they
/// were. Ids fit in 53 bits, as scripts' numbers hold them.
pub fn ids_by_path(mut data: SceneData) -> SceneData {
    let index: HashMap<EntityId, usize> = data
        .entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id, i))
        .collect();
    let path = |mut i: usize| {
        let mut names = Vec::new();
        for _ in 0..data.entities.len() {
            let e = &data.entities[i];
            names.push(e.name.as_str());
            match e.parent.and_then(|p| index.get(&p)) {
                Some(&p) => i = p,
                None => break,
            }
        }
        names.reverse();
        names.join("/")
    };
    // FNV-1a: the same everywhere and in every version, as ids saved in scenes need.
    let hash = |s: &str| {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in s.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut used: HashSet<u64> = HashSet::new();
    let mut remap: HashMap<EntityId, EntityId> = HashMap::new();
    for i in 0..data.entities.len() {
        // Siblings with the same name: told apart by their order.
        let p = path(i);
        let n = seen.entry(p.clone()).or_insert(0);
        *n += 1;
        let mut id = (hash(&format!("{p}#{n}")) & ((1 << 53) - 1)).max(1);
        while !used.insert(id) {
            id = (id % ((1 << 53) - 1)) + 1;
        }
        remap.insert(data.entities[i].id, EntityId(id));
    }
    for e in &mut data.entities {
        e.id = remap.get(&e.id).copied().unwrap_or(e.id);
        e.parent = e.parent.map(|p| remap.get(&p).copied().unwrap_or(p));
        for c in &mut e.components {
            c.entity_refs_mut(&mut |id| {
                if let Some(new) = remap.get(id) {
                    *id = *new;
                }
            });
        }
    }
    data
}

/// The prefabs `data` has instances of: its nested prefabs, and a variant's base.
pub fn nested(data: &SceneData) -> Vec<String> {
    let mut out: Vec<String> = data
        .entities
        .iter()
        .flat_map(|ed| ed.components.iter())
        .filter_map(|c| match c {
            ComponentData::PrefabLink(l) if l.root => Some(l.prefab.0.clone()),
            _ => None,
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The prefab a variant is made from: the one its top entity is an instance of.
pub fn base_of(data: &SceneData) -> Option<String> {
    data.entities.first().and_then(|ed| {
        ed.components.iter().find_map(|c| match c {
            ComponentData::PrefabLink(l) if l.root => Some(l.prefab.0.clone()),
            _ => None,
        })
    })
}

/// Whether `data` holds instances of `guid`, directly or through the prefabs it nests (which
/// `load` reads). Placing `guid` in such a prefab would put it inside itself.
pub fn depends_on(data: &SceneData, guid: &str, load: &dyn Fn(&str) -> Option<SceneData>) -> bool {
    let mut seen: HashSet<String> = HashSet::new();
    let mut todo = nested(data);
    while let Some(g) = todo.pop() {
        if g == guid {
            return true;
        }
        if seen.insert(g.clone())
            && let Some(d) = load(&g)
        {
            todo.extend(nested(&d));
        }
    }
    false
}

/// The prefab `data` with its instances of `inner` brought up to date (keeping what it
/// overrides); `None` if nothing changed.
pub fn sync_nested(data: &SceneData, inner: &Prefab) -> Option<SceneData> {
    let mut scene = Scene::from_data("prefab", data);
    let roots = instances(&scene, &inner.guid);
    if roots.is_empty() {
        return None;
    }
    for root in roots {
        sync(&mut scene, root, inner);
    }
    let out = scene.to_data();
    (out != *data).then_some(out)
}

/// Recomputes what the nested instances in `data` override, against their prefabs as `load`
/// reads them: after an Apply changed the entities they come from.
pub fn refresh_nested(data: &SceneData, load: &dyn Fn(&str) -> Option<Prefab>) -> SceneData {
    let mut scene = Scene::from_data("prefab", data);
    for guid in nested(data) {
        let Some(p) = load(&guid) else {
            continue;
        };
        for root in instances(&scene, &guid) {
            for e in linked(&scene, root, &guid).into_values() {
                update_overrides(&mut scene, e, &p);
            }
        }
    }
    scene.to_data()
}

/// A new variant of `base`: a prefab whose top is an instance of it, changing nothing yet.
pub fn variant(base: &Prefab) -> SceneData {
    let mut scene = Scene::new("variant");
    match instantiate(&mut scene, base, None, None) {
        Some(root) => make(&scene, root).0,
        None => SceneData::default(),
    }
}

/// Drops prefab links and points references to entities inside the prefab (scripts' fields,
/// joints, events' calls, rigs' targets…) at its own ids.
fn strip(components: &mut Vec<ComponentData>, ids: &HashMap<EntityId, EntityId>) {
    components.retain(|c| !matches!(c, ComponentData::PrefabLink(_)));
    for c in components.iter_mut() {
        c.entity_refs_mut(&mut |id| {
            if let Some(new) = ids.get(id) {
                *id = *new;
            }
        });
    }
}

/// Ties entities to the prefab `guid`, each to the id [`make`] gave it.
pub fn link(scene: &mut Scene, guid: &str, root: Entity, ids: &[(Entity, EntityId)]) {
    for &(e, source) in ids {
        scene.insert(
            e,
            PrefabLink {
                prefab: PrefabRef::new(guid),
                source,
                root: e == root,
                overrides: Vec::new(),
            },
        );
    }
}

/// Places an instance of `prefab` under `parent` (at `index`); returns its top entity.
pub fn instantiate(
    scene: &mut Scene,
    prefab: &Prefab,
    parent: Option<Entity>,
    index: Option<usize>,
) -> Option<Entity> {
    let (tops, map) = scene.paste_mapped(&prefab.data, parent, index);
    for (source, e) in map {
        scene.insert(
            e,
            PrefabLink {
                prefab: PrefabRef::new(&prefab.guid),
                source,
                root: tops.contains(&e),
                overrides: Vec::new(),
            },
        );
    }
    tops.first().copied()
}

/// The top entity of the instance `e` is part of.
pub fn instance_root(scene: &Scene, e: Entity) -> Option<Entity> {
    let guid = link_of(scene, e)?.prefab;
    scene
        .ancestors_and_self(e)
        .find(|&a| link_of(scene, a).is_some_and(|l| l.root && l.prefab == guid))
}

/// The top entities of every instance of `guid`.
pub fn instances(scene: &Scene, guid: &str) -> Vec<Entity> {
    scene
        .walk()
        .into_iter()
        .filter(|&e| link_of(scene, e).is_some_and(|l| l.root && l.prefab.0 == guid))
        .collect()
}

/// The prefabs the scene has instances of.
pub fn used(scene: &Scene) -> Vec<String> {
    let mut out: Vec<String> = scene
        .walk()
        .into_iter()
        .filter_map(|e| link_of(scene, e).filter(|l| l.root).map(|l| l.prefab.0))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// What the linked entity `e` changes from the entity it comes from.
pub fn overrides(scene: &Scene, e: Entity, prefab: &Prefab) -> Vec<String> {
    let mut out = Vec::new();
    let Some(link) = link_of(scene, e) else {
        return out;
    };
    let src = &prefab.template;
    let Some(s) = src.entity(link.source) else {
        return out;
    };
    if scene.name(e) != src.name(s) {
        out.push("name".to_owned());
    }
    if scene.is_active(e) != src.is_active(s) {
        out.push("active".to_owned());
    }
    if scene.tag(e) != src.tag(s) {
        out.push("tag".to_owned());
    }
    if scene.layer(e) != src.layer(s) {
        out.push("layer".to_owned());
    }
    if scene.statics(e) != src.statics(s) {
        out.push("static".to_owned());
    }
    for info in registry::components().iter().filter(|i| !i.hidden) {
        match (info.has(scene.world(), e), info.has(src.world(), s)) {
            (true, true) => {
                let mut paths = Vec::new();
                info.edit(scene.world(), e, &mut |ours| {
                    info.edit(src.world(), s, &mut |theirs| {
                        changed_paths(
                            theirs.as_partial_reflect(),
                            ours.as_partial_reflect(),
                            info.name,
                            &mut paths,
                        );
                    });
                });
                if link.root && info.name == "Transform" {
                    paths.retain(|p| {
                        !p.starts_with("Transform.position") && !p.starts_with("Transform.rotation")
                    });
                }
                out.extend(paths);
            }
            (true, false) => out.push(format!("+{}", info.name)),
            (false, true) => out.push(format!("-{}", info.name)),
            (false, false) => {}
        }
    }
    out
}

/// Writes `e`'s overrides into its link.
pub fn update_overrides(scene: &mut Scene, e: Entity, prefab: &Prefab) {
    let now = overrides(scene, e, prefab);
    if let Some(mut link) = link_of(scene, e)
        && link.overrides != now
    {
        link.overrides = now;
        scene.insert(e, link);
    }
}

/// The instance's entities that come from `guid`, by the prefab id they come from.
fn linked(scene: &Scene, root: Entity, guid: &str) -> HashMap<EntityId, Entity> {
    scene
        .subtree(root)
        .into_iter()
        .filter_map(|e| {
            link_of(scene, e)
                .filter(|l| l.prefab.0 == guid)
                .map(|l| (l.source, e))
        })
        .collect()
}

/// Brings the instance under `root` up to date with `prefab`, keeping its overrides: values
/// it changed, components it added or removed, and its place.
pub fn sync(scene: &mut Scene, root: Entity, prefab: &Prefab) {
    let guid = prefab.guid.clone();
    let mut by_source = linked(scene, root, &guid);
    let src = &prefab.template;
    for ed in &prefab.data.entities {
        let Some(s) = src.entity(ed.id) else {
            continue;
        };
        let Some(&e) = by_source.get(&ed.id) else {
            // New in the prefab: added under its parent's counterpart.
            let Some(parent) = ed.parent.and_then(|p| by_source.get(&p).copied()) else {
                continue;
            };
            let mut ed = ed.clone();
            ed.components
                .retain(|c| !matches!(c, ComponentData::PrefabLink(_)));
            let e = scene.spawn_from(&ed, Some(parent));
            scene.insert(
                e,
                PrefabLink {
                    prefab: PrefabRef::new(&guid),
                    source: ed.id,
                    root: false,
                    overrides: Vec::new(),
                },
            );
            by_source.insert(ed.id, e);
            continue;
        };
        let link = link_of(scene, e).unwrap_or_default();
        let has = |o: &str| link.overrides.iter().any(|x| x == o);
        // The prefab's structure.
        if !link.root {
            let want = ed.parent.and_then(|p| by_source.get(&p).copied());
            if want.is_some() && scene.parent(e) != want {
                scene.set_parent(e, want, None);
            }
        }
        if !has("name") {
            scene.set_name(e, &ed.name);
        }
        if !has("active") {
            scene.set_active(e, ed.active);
        }
        if !has("tag") {
            scene.set_tag(e, &ed.tag);
        }
        if !has("layer") {
            scene.set_layer(e, ed.layer);
        }
        if !has("static") {
            scene.set_statics(e, ed.statics);
        }
        for info in registry::components().iter().filter(|i| !i.hidden) {
            let ours = info.has(scene.world(), e);
            let theirs = info.has(src.world(), s);
            if ours && theirs {
                let prefix = format!("{}.", info.name);
                let mut keep: Vec<&str> = link
                    .overrides
                    .iter()
                    .filter_map(|o| o.strip_prefix(prefix.as_str()))
                    .collect();
                if link.root && info.name == "Transform" {
                    keep.extend(["position", "rotation"]);
                }
                info.edit(scene.world(), e, &mut |dst| {
                    let Ok(saved) = dst.reflect_clone() else {
                        return;
                    };
                    info.edit(src.world(), s, &mut |from| {
                        let _ = dst.try_apply(from.as_partial_reflect());
                    });
                    apply_paths(dst, saved.as_ref(), &keep);
                });
            } else if theirs && !has(&format!("-{}", info.name)) {
                if let Some(c) = ed.components.iter().find(|c| c.name() == info.name) {
                    c.clone().insert(scene.world_mut(), e);
                }
            } else if ours && !theirs && !has(&format!("+{}", info.name)) {
                info.remove(scene.world_mut(), e);
            }
        }
    }
    // Gone from the prefab: gone from the instance.
    let in_prefab: HashSet<EntityId> = prefab.data.entities.iter().map(|e| e.id).collect();
    for (source, e) in &by_source {
        if !in_prefab.contains(source) && *e != root && scene.contains(*e) {
            scene.despawn(*e);
        }
    }
    for e in linked(scene, root, &guid).into_values() {
        update_overrides(scene, e, prefab);
    }
}

/// Revert All: the instance becomes the prefab again, in its own place.
pub fn revert(scene: &mut Scene, root: Entity, prefab: &Prefab) {
    for e in linked(scene, root, &prefab.guid).into_values() {
        if let Some(mut link) = link_of(scene, e) {
            link.overrides.clear();
            scene.insert(e, link);
        }
    }
    sync(scene, root, prefab);
}

/// Reverts one override of `e`: `path`, or everything under it (`Mesh Renderer`).
pub fn revert_path(scene: &mut Scene, e: Entity, prefab: &Prefab, path: &str) {
    let Some(root) = instance_root(scene, e) else {
        return;
    };
    if let Some(mut link) = link_of(scene, e) {
        let under = format!("{path}.");
        link.overrides.retain(|o| {
            o != path && !o.starts_with(&under) && o.trim_start_matches(['+', '-']) != path
        });
        scene.insert(e, link);
    }
    sync(scene, root, prefab);
}

/// One override of `e` (`Component.field.path`) into the prefab: its data with that field as
/// the instance has it (ids kept), and the override gone from `e`'s link. `None` when the path
/// isn't a component's field of an entity of `prefab`.
pub fn apply_path(scene: &mut Scene, e: Entity, prefab: &Prefab, path: &str) -> Option<SceneData> {
    let mut link = link_of(scene, e).filter(|l| l.prefab.0 == prefab.guid)?;
    let (component, field) = path.split_once('.')?;
    let info = crate::registry::component(component)?;
    let mut value = None;
    info.edit(scene.world(), e, &mut |c| value = c.reflect_clone().ok());
    let value = value?;
    let data = Scene::from_data("prefab", &prefab.data);
    let target = data.entity(link.source)?;
    let mut done = false;
    info.edit(data.world(), target, &mut |c| {
        crate::registry::apply_paths(c, value.as_ref(), &[field]);
        done = true;
    });
    if !done {
        return None;
    }
    let under = format!("{path}.");
    link.overrides
        .retain(|o| o != path && !o.starts_with(&under));
    scene.insert(e, link);
    Some(data.to_data())
}

/// Apply All: the instance as the prefab's new data. Entities added in the instance join the
/// prefab (and are linked to it); the prefab's top keeps its own position and rotation.
pub fn apply(scene: &mut Scene, root: Entity, prefab: &Prefab) -> SceneData {
    let guid = prefab.guid.clone();
    let mut next = prefab
        .data
        .entities
        .iter()
        .map(|e| e.id.0)
        .max()
        .unwrap_or(0)
        + 1;
    let tree = scene.subtree(root);
    let inside: HashSet<Entity> = tree.iter().copied().collect();
    // Whole instances of other prefabs added in the instance: they join the prefab nested,
    // still linked to theirs (as `make` keeps them), not as plain entities.
    let added_nested: HashMap<Entity, PrefabLink> = tree
        .iter()
        .filter_map(|&e| {
            link_of(scene, e)
                .filter(|l| l.prefab.0 != guid)
                .filter(|_| instance_root(scene, e).is_some_and(|r| inside.contains(&r)))
                .map(|l| (e, l))
        })
        .collect();
    let mut to_prefab: HashMap<EntityId, EntityId> = HashMap::new();
    for &e in &tree {
        let source = match link_of(scene, e).filter(|l| l.prefab.0 == guid) {
            Some(l) => l.source,
            None => {
                let id = EntityId(next);
                next += 1;
                scene.insert(
                    e,
                    PrefabLink {
                        prefab: PrefabRef::new(&guid),
                        source: id,
                        root: false,
                        overrides: Vec::new(),
                    },
                );
                id
            }
        };
        to_prefab.insert(scene.id(e), source);
    }
    let old_root = prefab.data.entities.first().and_then(|ed| {
        ed.components.iter().find_map(|c| match c {
            ComponentData::Transform(t) => Some(*t),
            _ => None,
        })
    });
    let entities = tree
        .iter()
        .map(|&e| {
            let mut ed = scene.entity_data(e);
            ed.id = to_prefab.get(&ed.id).copied().unwrap_or(ed.id);
            ed.parent = if e == root {
                None
            } else {
                ed.parent.and_then(|p| to_prefab.get(&p).copied())
            };
            strip(&mut ed.components, &to_prefab);
            // Nested instances stay linked to their prefabs.
            let nested = prefab
                .data
                .entities
                .iter()
                .find(|p| p.id == ed.id)
                .and_then(|p| {
                    p.components
                        .iter()
                        .find(|c| matches!(c, ComponentData::PrefabLink(_)))
                })
                .cloned()
                .or_else(|| added_nested.get(&e).cloned().map(ComponentData::PrefabLink));
            if let Some(l) = nested {
                ed.components.push(l);
            }
            if e == root
                && let Some(old) = old_root
            {
                for c in &mut ed.components {
                    if let ComponentData::Transform(t) = c {
                        t.position = old.position;
                        t.rotation = old.rotation;
                    }
                }
            }
            ed
        })
        .collect();
    for &e in &tree {
        if let Some(mut link) = link_of(scene, e) {
            link.overrides.clear();
            scene.insert(e, link);
        }
    }
    SceneData {
        entities,
        settings: Default::default(),
    }
}

/// Unpack Completely: the instance's entities stop being part of a prefab.
pub fn unpack(scene: &mut Scene, root: Entity) {
    let Some(guid) = link_of(scene, root).map(|l| l.prefab) else {
        return;
    };
    for e in scene.subtree(root) {
        if link_of(scene, e).is_some_and(|l| l.prefab == guid) {
            let _ = scene.world_mut().remove_one::<PrefabLink>(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::components::{Color, Light, MeshRenderer, Transform};

    /// A prefab "Tower" with a child "Top" that has a mesh, made from a scene.
    fn tower() -> Prefab {
        let mut s = Scene::new("t");
        let root = s.spawn("Tower", None);
        let top = s.spawn("Top", Some(root));
        s.insert(top, MeshRenderer::with_mesh("builtin:cube"));
        s.set_transform(top, Transform::from_position(Vec3::Y));
        let (data, _) = make(&s, root);
        Prefab::new("tower-guid", data)
    }

    fn instance(s: &mut Scene, p: &Prefab, at: Vec3) -> Entity {
        let Some(root) = instantiate(s, p, None, None) else {
            unreachable!("the prefab has a top");
        };
        s.set_transform(root, Transform::from_position(at));
        root
    }

    fn top_of(s: &Scene, root: Entity) -> Entity {
        s.children(root)[0]
    }

    /// One override into the prefab: the field as the instance has it, the other overrides
    /// left as they are, the entity's id in the prefab kept.
    #[test]
    fn one_override_is_applied_to_the_prefab() {
        let p = tower();
        let mut s = Scene::new("level");
        let a = instance(&mut s, &p, Vec3::ZERO);
        let top = top_of(&s, a);
        let mut mr = s.get::<MeshRenderer>(top).unwrap_or_default();
        mr.color = Color::rgb(1.0, 0.0, 0.0);
        mr.cast_shadows = false;
        s.insert(top, mr);
        update_overrides(&mut s, top, &p);
        let Some(data) = apply_path(&mut s, top, &p, "Mesh Renderer.color") else {
            unreachable!("applied");
        };
        let source = link_of(&s, top).map(|l| l.source);
        let applied = data.entities.iter().find(|e| Some(e.id) == source);
        let colour = applied.and_then(|e| {
            e.components.iter().find_map(|c| match c {
                ComponentData::MeshRenderer(m) => Some((m.color, m.cast_shadows)),
                _ => None,
            })
        });
        assert_eq!(
            colour,
            Some((Color::rgb(1.0, 0.0, 0.0), true)),
            "only the colour"
        );
        let left = link_of(&s, top).map(|l| l.overrides).unwrap_or_default();
        assert_eq!(left, ["Mesh Renderer.cast_shadows"]);
        assert_eq!(data.entities.len(), p.data.entities.len());
        assert!(apply_path(&mut s, top, &p, "Nothing.here").is_none());
    }

    /// A prefab made of a car (a joint and an anti-roll bar between its wheels, a button
    /// calling a script on it): its components point at the prefab's own ids, and still at
    /// the same entities once ids are made from paths; an instance's point at the instance's.
    #[test]
    fn prefabs_keep_every_reference_inside_them() {
        use crate::components::{EventCall, Joint, UiButton};
        use crate::wheel::AntiRollBar;
        let mut s = Scene::new("t");
        let car = s.spawn("Car", None);
        let left = s.spawn("Wheel L", Some(car));
        let right = s.spawn("Wheel R", Some(car));
        let (l, r, c) = (s.id(left), s.id(right), s.id(car));
        s.insert(
            car,
            AntiRollBar {
                left: l,
                right: r,
                ..Default::default()
            },
        );
        s.insert(
            car,
            Joint {
                connected: r,
                ..Default::default()
            },
        );
        s.insert(
            left,
            UiButton {
                on_click: vec![EventCall {
                    target: c,
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let refs = |data: &SceneData| {
            let id = |n: &str| data.entities.iter().find(|e| e.name == n).map(|e| e.id);
            let mut found = vec![None; 4];
            for e in &data.entities {
                for c in &e.components {
                    match c {
                        ComponentData::AntiRollBar(b) => {
                            found[0] = Some(b.left);
                            found[1] = Some(b.right);
                        }
                        ComponentData::Joint(j) => found[2] = Some(j.connected),
                        ComponentData::UiButton(b) => found[3] = Some(b.on_click[0].target),
                        _ => {}
                    }
                }
            }
            let want: Vec<Option<EntityId>> = ["Wheel L", "Wheel R", "Wheel R", "Car"]
                .iter()
                .map(|n| id(n))
                .collect();
            assert_eq!(found, want);
        };
        let (data, _) = make(&s, car);
        refs(&data);
        let by_path = ids_by_path(data.clone());
        refs(&by_path);
        let p = Prefab::new("car-guid", by_path);
        let mut level = Scene::new("level");
        let root = instance(&mut level, &p, Vec3::ZERO);
        let kids = level.children(root);
        assert_eq!(
            level.get::<AntiRollBar>(root).map(|b| (b.left, b.right)),
            Some((level.id(kids[0]), level.id(kids[1])))
        );
        assert_eq!(
            level.get::<UiButton>(kids[0]).map(|b| b.on_click[0].target),
            Some(level.id(root))
        );
    }

    /// Ids by path: made again with a node added in front and the others moved round (a
    /// model's file edited), an instance keeps its overrides on the same entities.
    #[test]
    fn ids_by_path_keep_overrides_where_they_were() {
        let made = |names: &[&str]| {
            let mut s = Scene::new("m");
            let root = s.spawn("Model", None);
            for n in names {
                let e = s.spawn(n, Some(root));
                s.insert(e, MeshRenderer::with_mesh("builtin:cube"));
            }
            Prefab::new("model-guid", ids_by_path(make(&s, root).0))
        };
        let v1 = made(&["Arm", "Leg"]);
        let mut s = Scene::new("level");
        let root = instance(&mut s, &v1, Vec3::ZERO);
        let find = |s: &Scene, n: &str| s.children(root).into_iter().find(|&e| s.name(e) == n);
        let (Some(arm), Some(leg)) = (find(&s, "Arm"), find(&s, "Leg")) else {
            unreachable!("both placed");
        };
        s.set_active(leg, false);
        let mut mr = s.get::<MeshRenderer>(arm).unwrap_or_default();
        mr.color = Color::rgb(0.0, 1.0, 0.0);
        s.insert(arm, mr);
        update_overrides(&mut s, leg, &v1);
        update_overrides(&mut s, arm, &v1);
        let v2 = made(&["Hat", "Leg", "Arm"]);
        sync(&mut s, root, &v2);
        let names: Vec<String> = s.children(root).iter().map(|&e| s.name(e)).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(find(&s, "Hat").is_some(), "what's new comes in");
        assert!(!s.is_active(leg), "{names:?}");
        assert_eq!(
            s.get::<MeshRenderer>(arm).map(|m| m.color),
            Some(Color::rgb(0.0, 1.0, 0.0))
        );
        // Siblings with the same name get ids of their own; ids stay script-sized.
        let twins = made(&["Bone", "Bone"]);
        let ids: HashSet<EntityId> = twins.data.entities.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.iter().all(|i| i.0 > 0 && i.0 < 1 << 53));
        assert_eq!(
            made(&["Bone", "Bone"]).data,
            twins.data,
            "the same every time"
        );
    }

    #[test]
    fn instances_are_linked_and_start_without_overrides() {
        let p = tower();
        let mut s = Scene::new("level");
        let root = instance(&mut s, &p, Vec3::new(5.0, 0.0, 0.0));
        let top = top_of(&s, root);
        assert!(link_of(&s, root).is_some_and(|l| l.root));
        assert!(link_of(&s, top).is_some_and(|l| !l.root && l.prefab.0 == "tower-guid"));
        // Its place isn't an override.
        assert!(overrides(&s, root, &p).is_empty());
        assert!(overrides(&s, top, &p).is_empty());
        assert_eq!(instance_root(&s, top), Some(root));
        assert_eq!(instances(&s, "tower-guid"), vec![root]);
    }

    #[test]
    fn changes_to_the_prefab_reach_instances_but_not_their_overrides() {
        let p = tower();
        let mut s = Scene::new("level");
        let a = instance(&mut s, &p, Vec3::new(5.0, 0.0, 0.0));
        let b = instance(&mut s, &p, Vec3::new(-5.0, 0.0, 0.0));
        // Instance a paints its top red: an override of the colour only.
        let a_top = top_of(&s, a);
        let mut mr = s.get::<MeshRenderer>(a_top).unwrap_or_default();
        mr.color = Color::rgb(1.0, 0.0, 0.0);
        s.insert(a_top, mr);
        update_overrides(&mut s, a_top, &p);
        let o = link_of(&s, a_top).map(|l| l.overrides).unwrap_or_default();
        assert_eq!(
            o,
            [
                "Mesh Renderer.color.r",
                "Mesh Renderer.color.g",
                "Mesh Renderer.color.b"
            ]
        );

        // The prefab changes: its top is taller and gets a light; a child is added.
        let mut data = p.data.clone();
        for c in &mut data.entities[1].components {
            if let ComponentData::Transform(t) = c {
                t.scale = Vec3::new(1.0, 3.0, 1.0);
            }
            if let ComponentData::MeshRenderer(m) = c {
                m.color = Color::rgb(0.0, 0.0, 1.0);
            }
        }
        data.entities[1]
            .components
            .push(ComponentData::Light(Light::default()));
        let mut flag = data.entities[1].clone();
        flag.id = EntityId(9);
        flag.name = "Flag".into();
        flag.parent = Some(EntityId(2));
        data.entities.push(flag);
        let p2 = Prefab::new("tower-guid", data);
        sync(&mut s, a, &p2);
        sync(&mut s, b, &p2);

        for root in [a, b] {
            let top = top_of(&s, root);
            assert_eq!(s.transform(top).scale, Vec3::new(1.0, 3.0, 1.0));
            assert!(s.has::<Light>(top));
            assert_eq!(s.children(top).len(), 1, "the flag arrived");
        }
        // a keeps its red, an override; b turns blue.
        let colour = |e| s.get::<MeshRenderer>(e).map(|m| m.color);
        assert_eq!(colour(top_of(&s, a)), Some(Color::rgb(1.0, 0.0, 0.0)));
        assert_eq!(colour(top_of(&s, b)), Some(Color::rgb(0.0, 0.0, 1.0)));
        // Each keeps its place.
        assert_eq!(s.transform(a).position, Vec3::new(5.0, 0.0, 0.0));
        assert_eq!(s.transform(b).position, Vec3::new(-5.0, 0.0, 0.0));
    }

    /// A prefab "Castle" holding a Tower instance (nested), its tower painted red.
    fn castle(tower: &Prefab) -> Prefab {
        let mut s = Scene::new("c");
        let castle = s.spawn("Castle", None);
        let Some(t) = instantiate(&mut s, tower, Some(castle), None) else {
            unreachable!()
        };
        let top = top_of(&s, t);
        let mut mr = s.get::<MeshRenderer>(top).unwrap_or_default();
        mr.color = Color::rgb(1.0, 0.0, 0.0);
        s.insert(top, mr);
        update_overrides(&mut s, top, tower);
        let (data, _) = make(&s, castle);
        Prefab::new("castle-guid", data)
    }

    #[test]
    fn nested_prefabs_follow_the_prefab_they_hold() {
        let tower = tower();
        let castle = castle(&tower);
        assert_eq!(nested(&castle.data), vec!["tower-guid".to_owned()]);
        assert_eq!(base_of(&castle.data), None);
        // The tower grows a light; the castle's file catches up and keeps its red.
        let mut data = tower.data.clone();
        data.entities[1]
            .components
            .push(ComponentData::Light(Light::default()));
        let tower2 = Prefab::new("tower-guid", data);
        let Some(updated) = sync_nested(&castle.data, &tower2) else {
            unreachable!("the castle changes")
        };
        let castle2 = Prefab::new("castle-guid", updated);
        let t = castle2.template();
        let Some(top) = t.find("Top") else {
            unreachable!()
        };
        assert!(t.has::<Light>(top));
        assert_eq!(
            t.get::<MeshRenderer>(top).map(|m| m.color),
            Some(Color::rgb(1.0, 0.0, 0.0))
        );
        // Nothing more to do the second time.
        assert!(sync_nested(&castle2.data, &tower2).is_none());
        // Castles in a scene get the light from the castle's file.
        let mut s = Scene::new("level");
        let root = instance(&mut s, &castle, Vec3::ZERO);
        sync(&mut s, root, &castle2);
        let Some(top) = s.find("Top") else {
            unreachable!()
        };
        assert!(s.has::<Light>(top));
        // A tower can't go inside a castle that holds it, nor in itself.
        let load = |g: &str| (g == "tower-guid").then(|| tower.data.clone());
        assert!(depends_on(&castle.data, "tower-guid", &load));
        assert!(!depends_on(&tower.data, "castle-guid", &load));
    }

    #[test]
    fn variants_follow_their_base_and_keep_their_changes() {
        let tower = tower();
        let v = Prefab::new("variant-guid", variant(&tower));
        assert_eq!(base_of(&v.data), Some("tower-guid".to_owned()));
        assert_eq!(v.name(), "Tower");
        // The variant renames its top and paints it green.
        let mut s = Scene::from_data("v", &v.data);
        let Some(top) = s.find("Top") else {
            unreachable!()
        };
        let mut mr = s.get::<MeshRenderer>(top).unwrap_or_default();
        mr.color = Color::rgb(0.0, 1.0, 0.0);
        s.insert(top, mr);
        update_overrides(&mut s, top, &tower);
        let v = Prefab::new("variant-guid", s.to_data());
        // The base gets taller: the variant too, still green.
        let mut data = tower.data.clone();
        for c in &mut data.entities[1].components {
            if let ComponentData::Transform(t) = c {
                t.scale = Vec3::new(1.0, 4.0, 1.0);
            }
            if let ComponentData::MeshRenderer(m) = c {
                m.color = Color::rgb(0.0, 0.0, 1.0);
            }
        }
        let tower2 = Prefab::new("tower-guid", data);
        let Some(updated) = sync_nested(&v.data, &tower2) else {
            unreachable!()
        };
        let v2 = Prefab::new("variant-guid", updated);
        let t = v2.template();
        let Some(top) = t.find("Top") else {
            unreachable!()
        };
        assert_eq!(t.transform(top).scale, Vec3::new(1.0, 4.0, 1.0));
        assert_eq!(
            t.get::<MeshRenderer>(top).map(|m| m.color),
            Some(Color::rgb(0.0, 1.0, 0.0))
        );
    }

    /// A tower placed inside a castle's instance and applied: the castle's file holds it as
    /// a nested tower (linked to its prefab, following it), not as plain entities.
    #[test]
    fn apply_keeps_a_newly_added_nested_prefab_linked() {
        let tower = tower();
        let castle = castle(&tower);
        let mut s = Scene::new("level");
        let root = instance(&mut s, &castle, Vec3::ZERO);
        let Some(added) = instantiate(&mut s, &tower, Some(root), None) else {
            unreachable!()
        };
        s.set_name(added, "Second Tower");
        let data = apply(&mut s, root, &castle);
        let tops = data
            .entities
            .iter()
            .filter(|ed| {
                ed.components.iter().any(|c| {
                    matches!(c, ComponentData::PrefabLink(l) if l.root && l.prefab.0 == "tower-guid")
                })
            })
            .count();
        assert_eq!(tops, 2, "both towers are nested instances");
        let Some(second) = data.entities.iter().find(|ed| ed.name == "Second Tower") else {
            unreachable!()
        };
        let Some(top) = data.entities.iter().find(|ed| ed.parent == Some(second.id)) else {
            unreachable!()
        };
        assert!(
            top.components.iter().any(|c| matches!(
                c,
                ComponentData::PrefabLink(l) if !l.root && l.prefab.0 == "tower-guid"
            )),
            "its child too"
        );
        // So the castle's file follows the tower.
        let mut grown = tower.data.clone();
        grown.entities[1]
            .components
            .push(ComponentData::Light(Light::default()));
        let tower2 = Prefab::new("tower-guid", grown);
        let Some(updated) = sync_nested(&data, &tower2) else {
            unreachable!("the castle changes")
        };
        let t = Scene::from_data("c", &updated);
        let lit = t
            .walk()
            .into_iter()
            .filter(|&e| t.name(e) == "Top" && t.has::<Light>(e))
            .count();
        assert_eq!(lit, 2);
    }

    #[test]
    fn apply_keeps_nested_links_and_refresh_finds_their_overrides() {
        let tower = tower();
        let castle = castle(&tower);
        let mut s = Scene::new("level");
        let root = instance(&mut s, &castle, Vec3::ZERO);
        let Some(top) = s.find("Top") else {
            unreachable!()
        };
        s.set_name(top, "Spire");
        update_overrides(&mut s, top, &castle);
        let data = apply(&mut s, root, &castle);
        assert_eq!(nested(&data), vec!["tower-guid".to_owned()]);
        let load =
            |g: &str| (g == "tower-guid").then(|| Prefab::new("tower-guid", tower.data.clone()));
        let fixed = refresh_nested(&data, &load);
        let p = Prefab::new("castle-guid", fixed);
        let Some(spire) = p.template().find("Spire") else {
            unreachable!()
        };
        let o = link_of(p.template(), spire)
            .map(|l| l.overrides)
            .unwrap_or_default();
        assert!(o.contains(&"name".to_owned()), "{o:?}");
    }

    #[test]
    fn tag_layer_and_static_are_overrides_kept_through_updates() {
        let p = tower();
        let mut s = Scene::new("level");
        let root = instance(&mut s, &p, Vec3::ZERO);
        let top = top_of(&s, root);
        s.set_tag(top, "Enemy");
        s.set_layer(top, 9);
        s.set_statics(top, crate::components::StaticFlags::ALL);
        update_overrides(&mut s, top, &p);
        let o = link_of(&s, top).map(|l| l.overrides).unwrap_or_default();
        assert!(o.contains(&"tag".to_owned()) && o.contains(&"layer".to_owned()));
        assert!(o.contains(&"static".to_owned()), "{o:?}");
        sync(&mut s, root, &p);
        assert_eq!((s.tag(top), s.layer(top)), ("Enemy".to_owned(), 9));
        assert_eq!(s.statics(top), crate::components::StaticFlags::ALL);
        revert_path(&mut s, top, &p, "tag");
        assert_eq!(s.tag(top), "Untagged");
        assert_eq!(s.layer(top), 9);
    }

    #[test]
    fn apply_makes_the_instance_the_prefab_and_revert_undoes_overrides() {
        let p = tower();
        let mut s = Scene::new("level");
        let root = instance(&mut s, &p, Vec3::new(5.0, 0.0, 0.0));
        let top = top_of(&s, root);
        s.set_name(top, "Roof");
        let extra = s.spawn("Antenna", Some(top));
        update_overrides(&mut s, top, &p);
        assert_eq!(
            link_of(&s, top).map(|l| l.overrides),
            Some(vec!["name".to_owned()])
        );

        let data = apply(&mut s, root, &p);
        assert_eq!(data.entities.len(), 3);
        assert_eq!(data.entities[1].name, "Roof");
        // The prefab's top keeps its own place, and the antenna now belongs to the prefab.
        assert!(
            data.entities[0]
                .components
                .iter()
                .any(|c| matches!(c, ComponentData::Transform(t) if t.position == Vec3::ZERO))
        );
        assert!(link_of(&s, extra).is_some());
        let p2 = Prefab::new("tower-guid", data);
        sync(&mut s, root, &p2);
        assert!(overrides(&s, top, &p2).is_empty());

        // Revert All brings back what the prefab says.
        s.set_name(top, "Changed");
        s.insert(top, Light::default());
        update_overrides(&mut s, top, &p2);
        revert(&mut s, root, &p2);
        assert_eq!(s.name(top), "Roof");
        assert!(!s.has::<Light>(top));
        assert_eq!(s.transform(root).position, Vec3::new(5.0, 0.0, 0.0));
    }

    #[test]
    fn removed_from_the_prefab_means_removed_from_instances() {
        let p = tower();
        let mut s = Scene::new("level");
        let root = instance(&mut s, &p, Vec3::ZERO);
        let mut data = p.data.clone();
        data.entities.truncate(1);
        sync(&mut s, root, &Prefab::new("tower-guid", data));
        assert!(!s.has_children(root));
        unpack(&mut s, root);
        assert!(link_of(&s, root).is_none());
    }
}
