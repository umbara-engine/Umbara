//! What is selected: any number of entities, the last one picked being the active one,
//! which the inspector shows and the gizmo's pivot follows.

use umbara_scene::{Entity, EntityId, Scene};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    /// In the order they were picked; the last is the active one.
    items: Vec<Entity>,
}

impl Selection {
    pub fn one(e: Entity) -> Self {
        Selection { items: vec![e] }
    }

    /// The active entity: the last one picked.
    pub fn primary(&self) -> Option<Entity> {
        self.items.last().copied()
    }

    pub fn contains(&self, e: Entity) -> bool {
        self.items.contains(&e)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn as_slice(&self) -> &[Entity] {
        &self.items
    }

    /// Just `e`, or nothing.
    pub fn set(&mut self, e: Option<Entity>) {
        self.items.clear();
        self.items.extend(e);
    }

    /// These, the last one active.
    pub fn set_all(&mut self, list: impl IntoIterator<Item = Entity>) {
        self.items.clear();
        for e in list {
            self.add(e);
        }
    }

    /// Adds `e` (or makes it the active one if it was in already).
    pub fn add(&mut self, e: Entity) {
        self.items.retain(|&x| x != e);
        self.items.push(e);
    }

    /// Ctrl+click: in if it was out, out if it was in.
    pub fn toggle(&mut self, e: Entity) {
        if self.contains(e) {
            self.items.retain(|&x| x != e);
        } else {
            self.items.push(e);
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Forgets entities that are gone.
    pub fn retain_alive(&mut self, scene: &Scene) {
        self.items.retain(|&e| scene.contains(e));
    }

    /// The selected entities without those under another selected one, in hierarchy order:
    /// what moving, duplicating or deleting acts on.
    pub fn tops(&self, scene: &Scene) -> Vec<Entity> {
        // Looked up for each entity of the scene: a set, however much is selected.
        let set: umbara_scene::EntitySet = self.items.iter().copied().collect();
        scene
            .walk()
            .into_iter()
            .filter(|&e| {
                set.contains(&e)
                    && !scene
                        .parent(e)
                        .is_some_and(|p| scene.ancestors_and_self(p).any(|a| set.contains(&a)))
            })
            .collect()
    }

    pub fn ids(&self, scene: &Scene) -> Vec<EntityId> {
        self.items.iter().map(|&e| scene.id(e)).collect()
    }

    pub fn from_ids(scene: &Scene, ids: &[EntityId]) -> Self {
        Selection {
            items: ids.iter().filter_map(|&id| scene.entity(id)).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_picked_is_active_and_tops_skip_children() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let child = s.spawn("child", Some(a));
        let b = s.spawn("b", None);
        let mut sel = Selection::default();
        sel.add(b);
        sel.add(child);
        sel.add(a);
        assert_eq!(sel.primary(), Some(a));
        assert_eq!(sel.tops(&s), vec![a, b]);
        sel.toggle(a);
        assert_eq!(sel.primary(), Some(child));
        assert_eq!(sel.tops(&s), vec![child, b]);
        sel.toggle(a);
        assert_eq!(sel.len(), 3);
        // Ids survive the entities being made again (undo).
        let ids = sel.ids(&s);
        assert_eq!(Selection::from_ids(&s, &ids), sel);
        s.despawn(b);
        sel.retain_alive(&s);
        assert_eq!(sel.len(), 2);
    }
}
