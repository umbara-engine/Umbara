//! Three-way merges of scenes and prefabs, for version control: two people change the same
//! `.uscene` or `.uprefab` on two branches, and their changes are put together entity by
//! entity, component by component, field by field, from the version both started from.
//!
//! - An entity, a component or a field changed on one side only takes that side's change.
//! - Entities and components added or deleted on one side are added or deleted.
//! - The same field changed differently on both sides, or an entity deleted on one side and
//!   changed on the other, is a [`Conflict`]: the merge keeps our side and reports it.
//! - Entities keep the order (and so the place among their siblings) of the side that changed
//!   it; those only the other side has go after the entity they followed there.
//!
//! Entities are told apart by their [`EntityId`], random so that entities added on two
//! branches never share one. `umbara merge` runs this as Git's merge driver (see
//! `docs/concepts/version-control.md`).

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::components::EntityId;
use crate::{EntityData, SceneData};

/// Something both sides changed differently. The merge keeps our side.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    /// Where: the entity, the component and the field (`Player #12 › Transform › position`).
    pub at: String,
    /// What each side did.
    pub what: String,
}

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.at, self.what)
    }
}

/// A merge's result: the scene and what it couldn't decide.
#[derive(Clone, Debug)]
pub struct Merged {
    pub data: SceneData,
    pub conflicts: Vec<Conflict>,
}

/// Merges `ours` and `theirs`, both changed from `base`.
pub fn merge(base: &SceneData, ours: &SceneData, theirs: &SceneData) -> Merged {
    let mut conflicts = Vec::new();
    let index = |d: &SceneData| -> HashMap<EntityId, EntityData> {
        d.entities.iter().map(|e| (e.id, e.clone())).collect()
    };
    let (b, o, t) = (index(base), index(ours), index(theirs));
    let order = merge_order(base, ours, theirs);
    let mut entities = Vec::new();
    for id in order {
        let (eb, eo, et) = (b.get(&id), o.get(&id), t.get(&id));
        let name = eo
            .or(et)
            .or(eb)
            .map_or_else(String::new, |e| e.name.clone());
        let at = format!("{name} #{}", id.0);
        if let Some(e) = merge_entity(&at, eb, eo, et, &mut conflicts) {
            entities.push(e);
        }
    }
    let entities = hierarchy_order(entities, &mut conflicts);
    let settings = merge_json(
        "Scene settings",
        &base.settings,
        &ours.settings,
        &theirs.settings,
        &mut conflicts,
    )
    .unwrap_or_else(|| ours.settings.clone());
    Merged {
        data: SceneData { entities, settings },
        conflicts,
    }
}

/// Merges the RON texts of three versions of a scene or prefab (an empty `base`: added on
/// both sides). Returns the merged text and the conflicts.
pub fn merge_text(base: &str, ours: &str, theirs: &str) -> Result<(String, Vec<Conflict>), String> {
    let read = |text: &str, which: &str| -> Result<SceneData, String> {
        if text.trim().is_empty() {
            return Ok(SceneData::default());
        }
        ron::from_str(text).map_err(|e| format!("{which}: {e}"))
    };
    let m = merge(
        &read(base, "the common version")?,
        &read(ours, "our version")?,
        &read(theirs, "their version")?,
    );
    Ok((crate::data_to_ron(&m.data)?, m.conflicts))
}

/// The entities' order: the side that reordered them leads, and what only the other side
/// has goes after the entity it followed there.
fn merge_order(base: &SceneData, ours: &SceneData, theirs: &SceneData) -> Vec<EntityId> {
    let ids = |d: &SceneData| d.entities.iter().map(|e| e.id).collect::<Vec<_>>();
    let (b, o, t) = (ids(base), ids(ours), ids(theirs));
    let in_all: HashSet<EntityId> = {
        let (os, ts): (HashSet<_>, HashSet<_>) = (o.iter().collect(), t.iter().collect());
        b.iter()
            .filter(|id| os.contains(id) && ts.contains(id))
            .copied()
            .collect()
    };
    let common = |v: &[EntityId]| {
        v.iter()
            .filter(|id| in_all.contains(id))
            .copied()
            .collect::<Vec<_>>()
    };
    let (lead, other) = if common(&o) == common(&b) {
        (t, o)
    } else {
        (o, t)
    };
    let mut out = lead.clone();
    let mut placed: HashSet<EntityId> = out.iter().copied().collect();
    for (i, id) in other.iter().enumerate() {
        if placed.contains(id) {
            continue;
        }
        // After the nearest entity before it (on its side) that's already placed.
        let at = other[..i]
            .iter()
            .rev()
            .find_map(|p| out.iter().position(|x| x == p))
            .map_or(0, |p| p + 1);
        out.insert(at, *id);
        placed.insert(*id);
    }
    // Deleted on one side and untouched on the other: merged (or kept) by `merge_entity`.
    for id in b {
        if !placed.contains(&id) {
            out.push(id);
            placed.insert(id);
        }
    }
    out
}

/// One entity merged, or `None` if it's gone.
fn merge_entity(
    at: &str,
    b: Option<&EntityData>,
    o: Option<&EntityData>,
    t: Option<&EntityData>,
    conflicts: &mut Vec<Conflict>,
) -> Option<EntityData> {
    let (jb, jo, jt) = (
        b.and_then(entity_json),
        o.and_then(entity_json),
        t.and_then(entity_json),
    );
    // What can't go through JSON (a number JSON can't hold) is merged whole.
    let whole = (b.is_some() && jb.is_none())
        || (o.is_some() && jo.is_none())
        || (t.is_some() && jt.is_none());
    if whole {
        return pick(at, b, o, t, conflicts).cloned();
    }
    let merged = merge_value(at, jb.as_ref(), jo.as_ref(), jt.as_ref(), conflicts)?;
    match entity_from_json(merged) {
        Some(e) => Some(e),
        None => {
            conflicts.push(Conflict {
                at: at.to_owned(),
                what: "the merged entity isn't valid: ours is kept".to_owned(),
            });
            o.cloned()
        }
    }
}

/// An entity as JSON, its components by name (`{"Transform": {...}, ...}`) so they're merged
/// one by one.
fn entity_json(e: &EntityData) -> Option<Value> {
    let mut v = serde_json::to_value(e).ok()?;
    let obj = v.as_object_mut()?;
    let list = obj.remove("components")?;
    let mut by_name = Map::new();
    let mut order = Vec::new();
    for c in list.as_array()? {
        let (name, value) = match c {
            Value::Object(m) if m.len() == 1 => {
                m.iter().next().map(|(k, v)| (k.clone(), v.clone()))?
            }
            Value::String(s) => (s.clone(), Value::Null),
            _ => return None,
        };
        order.push(Value::String(name.clone()));
        by_name.insert(name, value);
    }
    obj.insert("components".to_owned(), Value::Object(by_name));
    // The components' order, kept apart: it decides the file's order, not what it holds.
    obj.insert("~order".to_owned(), Value::Array(order));
    Some(v)
}

fn entity_from_json(mut v: Value) -> Option<EntityData> {
    let obj = v.as_object_mut()?;
    let order: Vec<String> = obj
        .remove("~order")
        .and_then(|o| serde_json::from_value(o).ok())
        .unwrap_or_default();
    let Value::Object(mut by_name) = obj.remove("components")? else {
        return None;
    };
    let mut list = Vec::new();
    for name in order {
        if let Some(c) = by_name.remove(&name) {
            list.push(component_json(name, c));
        }
    }
    for (name, c) in by_name {
        list.push(component_json(name, c));
    }
    obj.insert("components".to_owned(), Value::Array(list));
    serde_json::from_value(v).ok()
}

fn component_json(name: String, c: Value) -> Value {
    if c.is_null() {
        Value::String(name)
    } else {
        let mut m = Map::new();
        m.insert(name, c);
        Value::Object(m)
    }
}

/// Merges any serializable value as JSON (`None` if it can't be).
fn merge_json<T: serde::Serialize + serde::de::DeserializeOwned>(
    at: &str,
    b: &T,
    o: &T,
    t: &T,
    conflicts: &mut Vec<Conflict>,
) -> Option<T> {
    let (jb, jo, jt) = (
        serde_json::to_value(b).ok()?,
        serde_json::to_value(o).ok()?,
        serde_json::to_value(t).ok()?,
    );
    let merged = merge_value(at, Some(&jb), Some(&jo), Some(&jt), conflicts)?;
    serde_json::from_value(merged).ok()
}

/// The three-way merge of a value (`None`: absent). Records (JSON objects) are merged key by
/// key; anything else is taken whole from the side that changed it.
fn merge_value(
    at: &str,
    b: Option<&Value>,
    o: Option<&Value>,
    t: Option<&Value>,
    conflicts: &mut Vec<Conflict>,
) -> Option<Value> {
    if o == t || t == b {
        return o.cloned();
    }
    if o == b {
        return t.cloned();
    }
    if let (Some(Value::Object(mo)), Some(Value::Object(mt))) = (o, t) {
        let mb = match b {
            Some(Value::Object(m)) => Some(m),
            None => None,
            // A value that became a record on both sides: merged as if new on both.
            Some(_) => None,
        };
        let mut keys: Vec<&String> = mo.keys().collect();
        for k in mt.keys().chain(mb.into_iter().flat_map(|m| m.keys())) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        let mut out = Map::new();
        for k in keys {
            // Component names and fields (and `~order`, the components' order); an entity's
            // `components` is left out of the path (`Camera #1 › Transform › position`).
            let here = if k == "components" && at.contains('#') && !at.contains(" › ") {
                at.to_owned()
            } else {
                format!("{at} › {k}")
            };
            if let Some(v) = merge_value(
                &here,
                mb.and_then(|m| m.get(k)),
                mo.get(k),
                mt.get(k),
                conflicts,
            ) {
                out.insert(k.clone(), v);
            }
        }
        return Some(Value::Object(out));
    }
    let what = match (o, t) {
        (None, Some(_)) => "deleted on our side, changed on theirs: deleted".to_owned(),
        (Some(_), None) => "changed on our side, deleted on theirs: ours is kept".to_owned(),
        (Some(o), Some(t)) => format!("ours {}, theirs {}: ours is kept", short(o), short(t)),
        (None, None) => return None,
    };
    // The order of an entity's components follows ours without a word.
    if !at.ends_with("~order") {
        conflicts.push(Conflict {
            at: at.to_owned(),
            what,
        });
    }
    o.cloned()
}

/// The same for values merged whole.
fn pick<'a, T: PartialEq>(
    at: &str,
    b: Option<&'a T>,
    o: Option<&'a T>,
    t: Option<&'a T>,
    conflicts: &mut Vec<Conflict>,
) -> Option<&'a T> {
    if o == t || t == b {
        return o;
    }
    if o == b {
        return t;
    }
    conflicts.push(Conflict {
        at: at.to_owned(),
        what: "changed on both sides: ours is kept".to_owned(),
    });
    o
}

/// A value in a few characters, for a conflict's description.
fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 60 {
        format!("{}…", s.chars().take(59).collect::<String>())
    } else {
        s
    }
}

/// The entities with parents before children, siblings in the merged order. An entity whose
/// parent is gone, or that ended up under itself (moved under each other on the two sides),
/// becomes a root, reported.
fn hierarchy_order(entities: Vec<EntityData>, conflicts: &mut Vec<Conflict>) -> Vec<EntityData> {
    let ids: HashSet<EntityId> = entities.iter().map(|e| e.id).collect();
    let mut entities = entities;
    for e in &mut entities {
        if let Some(p) = e.parent
            && !ids.contains(&p)
        {
            conflicts.push(Conflict {
                at: format!("{} #{}", e.name, e.id.0),
                what: "its parent was deleted on the other side: it's a root now".to_owned(),
            });
            e.parent = None;
        }
    }
    let mut children: HashMap<Option<EntityId>, Vec<usize>> = HashMap::new();
    for (i, e) in entities.iter().enumerate() {
        children.entry(e.parent).or_default().push(i);
    }
    let mut out_idx = Vec::with_capacity(entities.len());
    let mut seen = vec![false; entities.len()];
    let mut stack: Vec<usize> = children.get(&None).cloned().unwrap_or_default();
    stack.reverse();
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        out_idx.push(i);
        if let Some(kids) = children.get(&Some(entities[i].id)) {
            stack.extend(kids.iter().rev());
        }
    }
    // Under each other: roots now.
    for i in 0..entities.len() {
        if !seen[i] {
            conflicts.push(Conflict {
                at: format!("{} #{}", entities[i].name, entities[i].id.0),
                what: "moved under each other on the two sides: it's a root now".to_owned(),
            });
            entities[i].parent = None;
            let mut stack = vec![i];
            while let Some(j) = stack.pop() {
                if std::mem::replace(&mut seen[j], true) {
                    continue;
                }
                out_idx.push(j);
                if let Some(kids) = children.get(&Some(entities[j].id)) {
                    stack.extend(kids.iter().rev());
                }
            }
        }
    }
    let mut slots: Vec<Option<EntityData>> = entities.into_iter().map(Some).collect();
    out_idx
        .into_iter()
        .filter_map(|i| slots[i].take())
        .collect()
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::Scene;
    use crate::components::{Light, Transform};

    fn base() -> Scene {
        let mut s = Scene::new("t");
        let cam = s.spawn("Camera", None);
        s.set_transform(cam, Transform::from_position(Vec3::new(0.0, 1.0, 5.0)));
        let light = s.spawn("Light", None);
        s.insert(light, Light::default());
        let player = s.spawn("Player", None);
        s.spawn("Hat", Some(player));
        s
    }

    fn data(s: &Scene) -> SceneData {
        s.to_data()
    }

    #[test]
    fn changes_to_different_things_are_both_kept() {
        let b = base();
        let mut o = Scene::from_data("t", &data(&b));
        let mut t = Scene::from_data("t", &data(&b));
        // Ours: the camera moves, a Sword is added under the player, the hat is renamed.
        let cam = o.find("Camera").unwrap_or_else(|| unreachable!());
        o.set_transform(cam, Transform::from_position(Vec3::new(3.0, 1.0, 5.0)));
        let player = o.find("Player").unwrap_or_else(|| unreachable!());
        o.spawn("Sword", Some(player));
        let hat = o.find("Hat").unwrap_or_else(|| unreachable!());
        o.set_name(hat, "Cap");
        // Theirs: the camera is scaled, the light gets brighter, an Enemy is added, the hat
        // is switched off.
        let cam = t.find("Camera").unwrap_or_else(|| unreachable!());
        let mut tr = t.transform(cam);
        tr.scale = Vec3::splat(2.0);
        t.set_transform(cam, tr);
        let light = t.find("Light").unwrap_or_else(|| unreachable!());
        if let Some(mut l) = t.get::<Light>(light) {
            l.intensity = 9.0;
            t.insert(light, l);
        }
        t.spawn("Enemy", None);
        let hat = t.find("Hat").unwrap_or_else(|| unreachable!());
        t.set_active(hat, false);

        let m = merge(&data(&b), &data(&o), &data(&t));
        assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
        let s = Scene::from_data("t", &m.data);
        let cam = s.find("Camera").unwrap_or_else(|| unreachable!());
        assert_eq!(s.transform(cam).position, Vec3::new(3.0, 1.0, 5.0));
        assert_eq!(s.transform(cam).scale, Vec3::splat(2.0));
        let light = s.find("Light").unwrap_or_else(|| unreachable!());
        assert_eq!(s.get::<Light>(light).map(|l| l.intensity), Some(9.0));
        let cap = s.find("Cap").unwrap_or_else(|| unreachable!());
        assert!(!s.is_active(cap));
        let player = s.find("Player").unwrap_or_else(|| unreachable!());
        let kids: Vec<String> = s.children(player).iter().map(|&k| s.name(k)).collect();
        assert_eq!(kids, ["Cap", "Sword"]);
        assert!(s.find("Enemy").is_some());
        assert_eq!(s.walk().len(), 6);
    }

    #[test]
    fn the_same_field_changed_twice_is_a_conflict() {
        let b = base();
        let mut o = Scene::from_data("t", &data(&b));
        let mut t = Scene::from_data("t", &data(&b));
        let set_x = |s: &mut Scene, x: f32| {
            let cam = s.find("Camera").unwrap_or_else(|| unreachable!());
            s.set_transform(cam, Transform::from_position(Vec3::new(x, 1.0, 5.0)));
        };
        set_x(&mut o, 1.0);
        set_x(&mut t, 2.0);
        // And one side deletes the player that the other renames.
        let p = o.find("Player").unwrap_or_else(|| unreachable!());
        o.despawn(p);
        let p = t.find("Player").unwrap_or_else(|| unreachable!());
        t.set_name(p, "Hero");
        let m = merge(&data(&b), &data(&o), &data(&t));
        let at: Vec<&str> = m.conflicts.iter().map(|c| c.at.as_str()).collect();
        assert_eq!(m.conflicts.len(), 2, "{:?}", m.conflicts);
        assert!(at[0].starts_with("Camera #") && at[0].ends_with(" › Transform › position"));
        assert!(!at[0].contains("components"), "{}", at[0]);
        assert!(at[1].starts_with("Hero #"));
        let s = Scene::from_data("t", &m.data);
        let cam = s.find("Camera").unwrap_or_else(|| unreachable!());
        assert_eq!(s.transform(cam).position.x, 1.0, "ours is kept");
        assert!(
            s.find("Hero").is_none() && s.find("Hat").is_none(),
            "deleted"
        );
    }

    #[test]
    fn text_merges_and_new_ids_dont_collide() -> Result<(), String> {
        let b = base();
        let mut o = Scene::from_data("t", &data(&b));
        let mut t = Scene::from_data("t", &data(&b));
        o.spawn("A", None);
        t.spawn("B", None);
        let ours = o.to_ron()?;
        let (text, conflicts) = merge_text(&b.to_ron()?, &ours, &t.to_ron()?)?;
        assert!(conflicts.is_empty());
        let s = Scene::from_ron("t", &text)?;
        assert!(s.find("A").is_some() && s.find("B").is_some());
        // Merging with no change on their side gives ours, byte for byte.
        let (same, _) = merge_text(&b.to_ron()?, &ours, &b.to_ron()?)?;
        assert_eq!(same, ours);
        // Added on both sides (no common version).
        let (text, _) = merge_text("", &ours, &t.to_ron()?)?;
        assert!(Scene::from_ron("t", &text)?.find("B").is_some());
        Ok(())
    }

    #[test]
    fn entities_moved_under_each_other_end_up_roots() {
        let mut b = Scene::new("t");
        b.spawn("A", None);
        b.spawn("B", None);
        let mut o = Scene::from_data("t", &data(&b));
        let mut t = Scene::from_data("t", &data(&b));
        let (a, bb) = (
            o.find("A").unwrap_or_else(|| unreachable!()),
            o.find("B").unwrap_or_else(|| unreachable!()),
        );
        o.set_parent(a, Some(bb), None);
        let (a, bb) = (
            t.find("A").unwrap_or_else(|| unreachable!()),
            t.find("B").unwrap_or_else(|| unreachable!()),
        );
        t.set_parent(bb, Some(a), None);
        let m = merge(&data(&b), &data(&o), &data(&t));
        assert!(!m.conflicts.is_empty());
        let s = Scene::from_data("t", &m.data);
        assert_eq!(s.walk().len(), 2, "nothing lost");
    }
}
