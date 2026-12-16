//! Umbara's world: entities with a name, a place in a hierarchy (ordered
//! children) and components stored in a hecs `World`.
//!
//! The hierarchy lives in two internal components, `Parent` and `Children`, kept in step
//! by [`Scene`]'s methods; the order of the roots is kept by the scene itself.
//!
//! Every entity also has an [`EntityId`] that survives saving and loading: scene files
//! ([`SceneData`], written as RON) and the editor's undo refer to entities by it.

pub mod animation;
pub mod animator;
pub mod audio;
pub mod camera;
pub mod components;
pub mod curves;
pub mod decal;
pub mod deform;
pub mod history;
pub mod lines;
pub mod merge;
pub mod navigation;
pub mod par;
pub mod particles;
pub mod prefab;
pub mod registry;
pub mod rig;
pub mod settings;
pub mod spline;
pub mod tags;
pub mod terrain;
pub mod text;
pub mod volume;
pub mod wheel;

use std::collections::HashMap;

pub use components::EntityId;
pub use hecs::Entity;

/// Hashes entities quickly (a multiply a word): what's looked up by entity every frame, where
/// the standard hasher's resistance to crafted keys buys nothing.
#[derive(Clone, Copy, Default)]
pub struct EntityHasher(u64);

impl std::hash::Hasher for EntityHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.write_u64(u64::from(n));
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

/// A map by entity, hashed with [`EntityHasher`].
pub type EntityMap<V> = HashMap<Entity, V, std::hash::BuildHasherDefault<EntityHasher>>;
/// A set of entities, hashed with [`EntityHasher`].
pub type EntitySet = std::collections::HashSet<Entity, std::hash::BuildHasherDefault<EntityHasher>>;

use glam::{Mat4, Quat, Vec3};
use hecs::World;
use serde::{Deserialize, Serialize};

use components::{
    Camera, Inactive, Layer, Light, LightKind, MeshRenderer, Name, Tag, Transform, UNTAGGED,
};
use history::EntityState;
use registry::ComponentData;

struct Parent(Entity);

struct Children(Vec<Entity>);

pub struct Scene {
    pub name: String,
    /// Its lighting (sky, ambient, fog).
    pub settings: settings::SceneSettings,
    world: World,
    roots: Vec<Entity>,
    ids: HashMap<EntityId, Entity, std::hash::BuildHasherDefault<EntityHasher>>,
    /// Changes whenever entities come or go, move in the hierarchy or are renamed: what
    /// caches of paths and bindings check (unique across scenes, so a scene put back from a
    /// snapshot doesn't match another's).
    structure: u64,
    /// Values every material's shader reads for a property its material doesn't set itself
    /// (scripts' `Shader.set_global_*`), while the game runs; not saved.
    pub shader_globals: std::collections::BTreeMap<String, ShaderValue>,
    /// Each entity's place in hierarchy order, as of a `structure`: what puts what a query
    /// found in order without walking every entity (see [`Scene::active_with`]).
    order: std::sync::Mutex<Option<(u64, EntityMap<u32>)>>,
}

/// A value scripts give a shader's property: on one renderer ([`MaterialOverrides`]), or on
/// all of them ([`Scene::shader_globals`]). Numbers also set whole numbers and toggles;
/// colours are sRGB with alpha.
#[derive(Clone, Debug, PartialEq)]
pub enum ShaderValue {
    Number(f32),
    Color([f32; 4]),
    Vector([f32; 4]),
    /// A texture's GUID.
    Texture(String),
}

/// A root entity that lives on when another scene is loaded (scripts'
/// `Scene.dont_destroy`): it, its children and their scripts go on in the next scene.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Persistent;

/// A root entity a scene loaded on top of another brought (`Scene.load_additive`): the
/// scene's name, for `Scene.unload`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadedScene(pub String);

/// A mesh renderer's material properties as scripts set them (`renderer:set_float`…), over
/// its material's: that renderer alone changes. Kept while the game runs; not saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialOverrides(pub std::collections::BTreeMap<String, ShaderValue>);

/// A number no other scene structure has had.
fn next_structure() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Every entity's world matrix and whether it's active in the hierarchy, from one walk of
/// the scene: what a frame reads instead of climbing each entity's parents again.
pub struct WorldPass {
    /// Every entity, parents before children, in hierarchy order.
    pub order: Vec<Entity>,
    /// By entity id (no hashing: every frame looks entities up here many times), with the
    /// entity itself, so one of an earlier generation isn't taken for it: its world matrix,
    /// whether it's active and where it is in `order`.
    at: Vec<Option<(Entity, Mat4, bool, u32)>>,
}

impl WorldPass {
    fn get(&self, e: Entity) -> Option<&(Entity, Mat4, bool, u32)> {
        self.at
            .get(e.id() as usize)
            .and_then(Option::as_ref)
            .filter(|a| a.0 == e)
    }

    /// `e`'s world matrix (identity for an entity the scene doesn't have).
    pub fn matrix(&self, e: Entity) -> Mat4 {
        self.get(e).map_or(Mat4::IDENTITY, |a| a.1)
    }

    /// Puts `e` at `m` in the world, its descendants with it (each where its Transform puts
    /// it under its parent): what carries it elsewhere than its Transform says (a surface).
    pub fn set_matrix(&mut self, scene: &Scene, e: Entity, m: Mat4) {
        let Some(&(_, _, active, rank)) = self.get(e) else {
            return;
        };
        if let Some(Some(a)) = self.at.get_mut(e.id() as usize) {
            a.1 = m;
        }
        // Its descendants come right after it, parents first.
        let mut moved = vec![e];
        for &c in &self.order[rank as usize + 1..] {
            let Some(parent) = scene.parent(c).filter(|p| moved.contains(p)) else {
                break;
            };
            let local = scene
                .get_ref::<Transform>(c)
                .map_or(Mat4::IDENTITY, |t| t.matrix());
            let pm = self.matrix(parent);
            if let Some(Some(a)) = self.at.get_mut(c.id() as usize) {
                a.1 = pm * local;
            }
            moved.push(c);
        }
        let _ = active;
    }

    /// Whether `e` and all its ancestors are on.
    pub fn active(&self, e: Entity) -> bool {
        self.get(e).is_some_and(|a| a.2)
    }

    /// The entities active in the hierarchy, in hierarchy order.
    pub fn active_entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.order.iter().copied().filter(|&e| self.active(e))
    }

    /// Of `found`, those active in the hierarchy, in hierarchy order (each once): what
    /// `active_entities` gives of them, without walking every entity.
    pub fn active_in_order(&self, found: impl Iterator<Item = Entity>) -> Vec<Entity> {
        let mut at: Vec<(u32, Entity)> = found
            .filter_map(|e| self.get(e).filter(|a| a.2).map(|a| (a.3, e)))
            .collect();
        at.sort_unstable_by_key(|a| a.0);
        at.dedup_by_key(|a| a.0);
        at.into_iter().map(|a| a.1).collect()
    }
}

/// A scene as its file stores it: the entities in hierarchy order, parents first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneData {
    pub entities: Vec<EntityData>,
    /// Its lighting (sky, ambient, fog).
    #[serde(default, skip_serializing_if = "is_default_settings")]
    pub settings: settings::SceneSettings,
}

fn is_default_settings(s: &settings::SceneSettings) -> bool {
    *s == settings::SceneSettings::default()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EntityData {
    pub id: EntityId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<EntityId>,
    /// Switched on (written only when it isn't).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub active: bool,
    /// Its tag (written only when it has one).
    #[serde(default = "untagged", skip_serializing_if = "is_untagged")]
    pub tag: String,
    /// Its layer (written only when it isn't 0, "Default").
    #[serde(default, skip_serializing_if = "is_zero")]
    pub layer: u8,
    /// What it promises not to change while the game runs (written only when it promises
    /// something).
    #[serde(default, rename = "static", skip_serializing_if = "is_not_static")]
    pub statics: components::StaticFlags,
    #[serde(default)]
    pub components: Vec<ComponentData>,
}

fn is_not_static(s: &components::StaticFlags) -> bool {
    !s.any()
}

fn untagged() -> String {
    UNTAGGED.to_owned()
}

fn is_untagged(t: &str) -> bool {
    t == UNTAGGED
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

impl Scene {
    pub fn new(name: impl Into<String>) -> Self {
        Scene {
            name: name.into(),
            settings: Default::default(),
            world: World::new(),
            roots: Vec::new(),
            ids: Default::default(),
            structure: next_structure(),
            shader_globals: Default::default(),
            order: std::sync::Mutex::new(None),
        }
    }

    /// What changes whenever entities come or go, move in the hierarchy or are renamed.
    pub fn structure(&self) -> u64 {
        self.structure
    }

    /// Every entity's world matrix and activity, in one walk (see [`WorldPass`]).
    pub fn world_pass(&self) -> WorldPass {
        // Room for every entity at once (ids run a little past their count when some were
        // despawned): no growing, and copying, thousands of matrices as they're met.
        let n = self.world.len() as usize;
        let mut order = Vec::with_capacity(n);
        let mut at: Vec<Option<(Entity, Mat4, bool, u32)>> = Vec::with_capacity(n + n / 4 + 64);
        let mut stack: Vec<(Entity, Mat4, bool)> = self
            .roots
            .iter()
            .rev()
            .map(|&e| (e, Mat4::IDENTITY, true))
            .collect();
        // What's read of each entity, borrowed once for the walk (not once an entity).
        let view = self
            .world
            .view::<(Option<&Transform>, Option<&Children>, Option<&Inactive>)>();
        while let Some((e, parent, parent_active)) = stack.pop() {
            let (local, children, inactive) = view.get(e).unwrap_or((None, None, None));
            let m = match local {
                Some(t) => parent * t.matrix(),
                None => parent,
            };
            let active = parent_active && inactive.is_none();
            let rank = order.len() as u32;
            order.push(e);
            let i = e.id() as usize;
            if at.len() <= i {
                at.resize(i + 1, None);
            }
            at[i] = Some((e, m, active, rank));
            if let Some(c) = children {
                stack.extend(c.0.iter().rev().map(|&c| (c, m, active)));
            }
        }
        WorldPass { order, at }
    }

    /// `e`'s component `T`, borrowed (no copy): for reading in a loop.
    pub fn get_ref<T: hecs::Component>(&self, e: Entity) -> Option<hecs::Ref<'_, T>> {
        self.world.get::<&T>(e).ok()
    }

    /// The scene in its file form.
    pub fn to_data(&self) -> SceneData {
        let entities = self
            .walk()
            .into_iter()
            .map(|e| self.entity_data(e))
            .collect();
        SceneData {
            entities,
            settings: self.settings.clone(),
        }
    }

    fn entity_data(&self, e: Entity) -> EntityData {
        EntityData {
            id: self.id(e),
            name: self.name(e),
            parent: self.parent(e).map(|p| self.id(p)),
            active: self.is_active(e),
            tag: self.tag(e),
            layer: self.layer(e),
            statics: self.statics(e),
            components: registry::components()
                .iter()
                .filter_map(|info| info.save(&self.world, e))
                .collect(),
        }
    }

    /// A scene built from its file form. Entities whose parent isn't in the file (or would be
    /// their own ancestor) become roots. A parent may come after its children in the file.
    /// An id the file gives twice (a bad merge, a hand edit) is the first entity's: the later
    /// one gets a new id, so both are there and can be found.
    pub fn from_data(name: impl Into<String>, data: &SceneData) -> Self {
        let mut scene = Scene::new(name);
        scene.settings = data.settings.clone();
        let mut made = Vec::with_capacity(data.entities.len());
        let given: std::collections::HashSet<EntityId> =
            data.entities.iter().map(|ed| ed.id).collect();
        for ed in &data.entities {
            let id = if scene.ids.contains_key(&ed.id) {
                // Not one the file gives later either.
                loop {
                    let id = scene.new_id();
                    if !given.contains(&id) {
                        break id;
                    }
                }
            } else {
                ed.id
            };
            let e = scene.world.spawn((Name(ed.name.clone()), id));
            scene.ids.insert(id, e);
            scene.fill(e, ed);
            made.push(e);
        }
        // Then the hierarchy, in the file's order (siblings keep theirs).
        for (ed, &e) in data.entities.iter().zip(&made) {
            let parent = ed
                .parent
                .and_then(|p| scene.entity(p))
                .filter(|&p| p != e && !scene.is_ancestor(e, p));
            scene.attach(e, parent, None);
        }
        scene
    }

    /// Gives `e` what `ed` holds besides its identity: components and active state.
    fn fill(&mut self, e: Entity, ed: &EntityData) {
        for c in &ed.components {
            c.clone().insert(&mut self.world, e);
        }
        if !self.world.satisfies::<&Transform>(e) {
            let _ = self.world.insert_one(e, Transform::default());
        }
        if !ed.active {
            let _ = self.world.insert_one(e, Inactive);
        }
        self.set_tag(e, &ed.tag);
        self.set_layer(e, ed.layer);
        self.set_statics(e, ed.statics);
    }

    /// The entities in `list` and everything under them, as a clipboard holds them: the
    /// topmost ones (in hierarchy order) without a parent, the rest under theirs.
    pub fn copy(&self, list: &[Entity]) -> SceneData {
        let picked: std::collections::HashSet<Entity> = list.iter().copied().collect();
        let mut entities = Vec::new();
        for e in self.walk() {
            if !picked.contains(&e) {
                continue;
            }
            let covered = self
                .parent(e)
                .is_some_and(|p| self.ancestors_and_self(p).any(|a| picked.contains(&a)));
            if covered {
                continue;
            }
            for (i, d) in self.subtree(e).into_iter().enumerate() {
                let mut data = self.entity_data(d);
                if i == 0 {
                    data.parent = None;
                }
                entities.push(data);
            }
        }
        SceneData {
            entities,
            settings: Default::default(),
        }
    }

    /// Adds copies of what [`Scene::copy`] took, with new ids: its top entities go under
    /// `parent` (the roots if `None`) from `index` on (the end if `None`). Returns them.
    pub fn paste(
        &mut self,
        data: &SceneData,
        parent: Option<Entity>,
        index: Option<usize>,
    ) -> Vec<Entity> {
        self.paste_mapped(data, parent, index).0
    }

    /// As [`Scene::paste`], also saying which new entity each id of `data` became. Script
    /// fields that pointed at entities of `data` point at their copies.
    pub fn paste_mapped(
        &mut self,
        data: &SceneData,
        parent: Option<Entity>,
        index: Option<usize>,
    ) -> (Vec<Entity>, HashMap<EntityId, Entity>) {
        let parent = parent.filter(|p| self.world.contains(*p));
        let mut new_ids: HashMap<EntityId, Entity> = HashMap::new();
        let mut tops = Vec::new();
        for ed in &data.entities {
            let id = self.new_id();
            let e = self.world.spawn((Name(ed.name.clone()), id));
            self.ids.insert(id, e);
            self.fill(e, ed);
            match ed.parent.and_then(|p| new_ids.get(&p).copied()) {
                Some(p) => self.attach(e, Some(p), None),
                None => {
                    self.attach(e, parent, index.map(|i| i + tops.len()));
                    tops.push(e);
                }
            }
            new_ids.insert(ed.id, e);
        }
        let map: HashMap<EntityId, EntityId> =
            new_ids.iter().map(|(&old, &e)| (old, self.id(e))).collect();
        let made: Vec<Entity> = new_ids.values().copied().collect();
        self.remap_refs(&map, &made);
        (tops, new_ids)
    }

    /// In the components of `entities` (their scripts' fields, the calls their interface
    /// events make, the bodies their joints tie them to, their probe anchors, rigs' targets,
    /// whatever holds another entity's id), points references to `map`'s keys at its values:
    /// copies refer to each other.
    pub fn remap_refs(&mut self, map: &HashMap<EntityId, EntityId>, entities: &[Entity]) {
        for &e in entities {
            registry::entity_refs_in(&self.world, e, &mut |id| {
                if let Some(new) = map.get(id) {
                    *id = *new;
                }
            });
        }
    }

    /// A new entity (with a new id) holding what `ed` holds, last under `parent`.
    pub fn spawn_from(&mut self, ed: &EntityData, parent: Option<Entity>) -> Entity {
        let id = self.new_id();
        let e = self.world.spawn((Name(ed.name.clone()), id));
        self.ids.insert(id, e);
        self.fill(e, ed);
        self.attach(e, parent.filter(|p| self.world.contains(*p)), None);
        e
    }

    /// `e`, its parent, its parent's parent…
    pub fn ancestors_and_self(&self, e: Entity) -> impl Iterator<Item = Entity> + '_ {
        std::iter::successors(Some(e), |&c| self.parent(c))
    }

    /// Whether `e` itself is switched on.
    pub fn is_active(&self, e: Entity) -> bool {
        !self.world.satisfies::<&Inactive>(e)
    }

    /// Switches `e` on or off (what's under it follows, without changing its own flag).
    pub fn set_active(&mut self, e: Entity, active: bool) {
        if active {
            let _ = self.world.remove_one::<Inactive>(e);
        } else if self.world.contains(e) {
            let _ = self.world.insert_one(e, Inactive);
        }
    }

    /// Whether `e` and all its ancestors are on: whether it's drawn and its scripts run.
    pub fn active_in_hierarchy(&self, e: Entity) -> bool {
        self.ancestors_and_self(e).all(|a| self.is_active(a))
    }

    /// The scene as RON text, for a `.uscene` file.
    pub fn to_ron(&self) -> Result<String, String> {
        data_to_ron(&self.to_data())
    }

    /// A scene read from the RON text of a `.uscene` file.
    pub fn from_ron(name: impl Into<String>, text: &str) -> Result<Scene, String> {
        let data: SceneData = ron::from_str(text).map_err(|e| e.to_string())?;
        Ok(Scene::from_data(name, &data))
    }

    pub fn id(&self, e: Entity) -> EntityId {
        self.world
            .get::<&EntityId>(e)
            .map(|id| *id)
            .unwrap_or_default()
    }

    /// The entity with the stable id `id`.
    pub fn entity(&self, id: EntityId) -> Option<Entity> {
        self.ids
            .get(&id)
            .copied()
            .filter(|e| self.world.contains(*e))
    }

    /// The first entity named `name`, in hierarchy order: the walk stops there, and no name
    /// is copied on the way.
    pub fn find(&self, name: &str) -> Option<Entity> {
        let mut stack: Vec<Entity> = self.roots.iter().rev().copied().collect();
        while let Some(e) = stack.pop() {
            if self.has_name(e, name) {
                return Some(e);
            }
            if let Ok(c) = self.world.get::<&Children>(e) {
                stack.extend(c.0.iter().rev().copied());
            }
        }
        None
    }

    /// Whether `e` is named `name` (without copying its name, as [`Scene::name`] does).
    pub fn has_name(&self, e: Entity, name: &str) -> bool {
        self.world.get::<&Name>(e).is_ok_and(|n| n.0 == name)
    }

    /// A new entity's id: random, so entities added on two branches of a project don't
    /// take the same one (see [`merge`]). Within 53 bits, which scripts' numbers hold exactly.
    fn new_id(&mut self) -> EntityId {
        loop {
            let id = EntityId(random_id());
            if !self.ids.contains_key(&id) {
                return id;
            }
        }
    }

    /// What a new scene starts with: a camera, a light, a global post-processing volume, a
    /// ground plane and a cube.
    pub fn default_3d(name: impl Into<String>) -> Self {
        let mut scene = Scene::new(name);
        let camera = scene.spawn("Main Camera", None);
        scene.set_transform(
            camera,
            Transform::from_position(Vec3::new(0.0, 2.5, 7.0)).looking_at(Vec3::new(0.0, 0.5, 0.0)),
        );
        scene.insert(camera, Camera::default());
        scene.insert(camera, components::AudioListener::default());

        let light = scene.spawn("Directional Light", None);
        scene.set_transform(
            light,
            Transform {
                position: Vec3::new(0.0, 3.0, 0.0),
                rotation: Quat::from_euler(
                    glam::EulerRot::YXZ,
                    (-30f32).to_radians(),
                    (-50f32).to_radians(),
                    0.0,
                ),
                ..Default::default()
            },
        );
        scene.insert(light, Light::default());

        // A global volume: the scene's look (the graphics settings' default profile until it
        // names another).
        let post = scene.spawn("Post Process Volume", None);
        scene.insert(post, components::Volume::default());

        // Planes are 10 × 10 units.
        let ground = scene.spawn("Ground", None);
        scene.insert(
            ground,
            MeshRenderer {
                color: components::Color::rgb(0.55, 0.57, 0.6),
                ..MeshRenderer::with_mesh("builtin:plane")
            },
        );
        if let Some(c) = components::Collider::for_builtin("builtin:plane") {
            scene.insert(ground, c);
        }

        let cube = scene.spawn("Cube", None);
        scene.set_transform(cube, Transform::from_position(Vec3::new(0.0, 0.5, 0.0)));
        scene.insert(cube, MeshRenderer::with_mesh("builtin:cube"));
        if let Some(c) = components::Collider::for_builtin("builtin:cube") {
            scene.insert(cube, c);
        }

        scene
    }

    pub fn world(&self) -> &World {
        &self.world
    }

    pub fn world_mut(&mut self) -> &mut World {
        self.structure = next_structure();
        &mut self.world
    }

    pub fn contains(&self, e: Entity) -> bool {
        self.world.contains(e)
    }

    /// A new entity named `name` with a default transform, the last child of `parent` (or the
    /// last root).
    pub fn spawn(&mut self, name: &str, parent: Option<Entity>) -> Entity {
        let id = self.new_id();
        let e = self
            .world
            .spawn((Name(name.to_owned()), id, Transform::default()));
        self.ids.insert(id, e);
        self.attach(e, parent.filter(|p| self.world.contains(*p)), None);
        e
    }

    pub fn insert<T: hecs::Component>(&mut self, e: Entity, component: T) {
        let _ = self.world.insert_one(e, component);
    }

    /// `e`'s component `T` taken off. Like [`Scene::insert`], not a change of
    /// [`Scene::structure`] (what's found by path stays found), as [`Scene::world_mut`] is.
    pub fn remove<T: hecs::Component>(&mut self, e: Entity) -> Option<T> {
        self.world.remove_one::<T>(e).ok()
    }

    pub fn has<T: hecs::Component>(&self, e: Entity) -> bool {
        self.world.satisfies::<&T>(e)
    }

    /// A copy of `e`'s component `T`.
    pub fn get<T: hecs::Component + Clone>(&self, e: Entity) -> Option<T> {
        self.world.get::<&T>(e).ok().map(|c| (*c).clone())
    }

    pub fn name(&self, e: Entity) -> String {
        self.world
            .get::<&Name>(e)
            .map(|n| n.0.clone())
            .unwrap_or_default()
    }

    pub fn set_name(&mut self, e: Entity, name: &str) {
        if let Ok(mut n) = self.world.get::<&mut Name>(e) {
            self.structure = next_structure();
            name.clone_into(&mut n.0);
        }
    }

    /// The tag of `e`, "Untagged" if it has none.
    pub fn tag(&self, e: Entity) -> String {
        self.world
            .get::<&Tag>(e)
            .map(|t| t.0.clone())
            .unwrap_or_else(|_| UNTAGGED.to_owned())
    }

    pub fn set_tag(&mut self, e: Entity, tag: &str) {
        if tag.is_empty() || tag == UNTAGGED {
            let _ = self.world.remove_one::<Tag>(e);
        } else if self.world.contains(e) {
            let _ = self.world.insert_one(e, Tag(tag.to_owned()));
        }
    }

    /// The layer of `e`, 0 if it has none.
    pub fn layer(&self, e: Entity) -> u8 {
        self.world.get::<&Layer>(e).map(|l| l.0).unwrap_or(0)
    }

    pub fn set_layer(&mut self, e: Entity, layer: u8) {
        let layer = layer.min(components::LAYERS as u8 - 1);
        if layer == 0 {
            let _ = self.world.remove_one::<Layer>(e);
        } else if self.world.contains(e) {
            let _ = self.world.insert_one(e, Layer(layer));
        }
    }

    /// What `e` promises not to change while the game runs (nothing, if it has no flags).
    pub fn statics(&self, e: Entity) -> components::StaticFlags {
        self.world
            .get::<&components::StaticFlags>(e)
            .map(|s| *s)
            .unwrap_or_default()
    }

    pub fn set_statics(&mut self, e: Entity, s: components::StaticFlags) {
        if !s.any() {
            let _ = self.world.remove_one::<components::StaticFlags>(e);
        } else if self.world.contains(e) {
            let _ = self.world.insert_one(e, s);
        }
    }

    /// The entities tagged `tag`, in hierarchy order.
    pub fn with_tag(&self, tag: &str) -> Vec<Entity> {
        self.walk()
            .into_iter()
            .filter(|&e| self.tag(e) == tag)
            .collect()
    }

    pub fn transform(&self, e: Entity) -> Transform {
        self.get::<Transform>(e).unwrap_or_default()
    }

    pub fn set_transform(&mut self, e: Entity, t: Transform) {
        if let Ok(mut c) = self.world.get::<&mut Transform>(e) {
            *c = t;
        }
    }

    pub fn roots(&self) -> &[Entity] {
        &self.roots
    }

    pub fn children(&self, e: Entity) -> Vec<Entity> {
        self.world
            .get::<&Children>(e)
            .map(|c| c.0.clone())
            .unwrap_or_default()
    }

    pub fn has_children(&self, e: Entity) -> bool {
        self.world
            .get::<&Children>(e)
            .is_ok_and(|c| !c.0.is_empty())
    }

    pub fn parent(&self, e: Entity) -> Option<Entity> {
        self.world.get::<&Parent>(e).ok().map(|p| p.0)
    }

    /// Whether `ancestor` is `e` or above it.
    pub fn is_ancestor(&self, ancestor: Entity, e: Entity) -> bool {
        let mut cur = Some(e);
        while let Some(c) = cur {
            if c == ancestor {
                return true;
            }
            cur = self.parent(c);
        }
        false
    }

    /// Every entity, parents before their children, in hierarchy order.
    pub fn walk(&self) -> Vec<Entity> {
        let mut out = Vec::new();
        let mut stack: Vec<Entity> = self.roots.iter().rev().copied().collect();
        while let Some(e) = stack.pop() {
            out.push(e);
            if let Ok(c) = self.world.get::<&Children>(e) {
                stack.extend(c.0.iter().rev().copied());
            }
        }
        out
    }

    /// The entities active in the hierarchy, parents before their children, in hierarchy
    /// order: [`Scene::walk`] without what's switched off or under it, in one pass (rather
    /// than asking each entity's ancestors).
    pub fn walk_active(&self) -> Vec<Entity> {
        let mut out = Vec::new();
        let mut stack: Vec<Entity> = self.roots.iter().rev().copied().collect();
        while let Some(e) = stack.pop() {
            if !self.is_active(e) {
                continue;
            }
            out.push(e);
            if let Ok(c) = self.world.get::<&Children>(e) {
                stack.extend(c.0.iter().rev().copied());
            }
        }
        out
    }

    /// Puts `list` in hierarchy order (as [`Scene::walk`] has them). Entities the scene
    /// doesn't have go last.
    pub fn sort_in_hierarchy_order(&self, list: &mut [Entity]) {
        self.sort_in_hierarchy_order_by(list, |&e| e);
    }

    /// Puts `list` in hierarchy order by the entity `key` gives of each (as
    /// [`Scene::sort_in_hierarchy_order`] does), each one's place looked up once.
    pub fn sort_in_hierarchy_order_by<T>(&self, list: &mut [T], key: impl Fn(&T) -> Entity) {
        if list.len() < 2 {
            return;
        }
        let mut order = self
            .order
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if order.as_ref().is_none_or(|(s, _)| *s != self.structure) {
            let walk = self.walk();
            let mut places = EntityMap::default();
            places.reserve(walk.len());
            for (i, e) in walk.into_iter().enumerate() {
                places.insert(e, i as u32);
            }
            *order = Some((self.structure, places));
        }
        if let Some((_, places)) = order.as_ref() {
            list.sort_by_cached_key(|t| places.get(&key(t)).copied().unwrap_or(u32::MAX));
        }
    }

    /// The entities with a `T` active in the hierarchy, in hierarchy order, as `pass` (this
    /// scene's) has them: found by the component, not by walking every entity.
    pub fn pass_with<T: hecs::Component>(&self, pass: &WorldPass) -> Vec<Entity> {
        pass.active_in_order(self.world.query::<(Entity, &T)>().iter().map(|(e, _)| e))
    }

    /// The entities with a `T` that are active in the hierarchy, in hierarchy order: what a
    /// frame's systems step, found by asking for `T` rather than by walking every entity.
    pub fn active_with<T: hecs::Component>(&self) -> Vec<Entity> {
        let mut found: Vec<Entity> = self
            .world
            .query::<(Entity, &T)>()
            .iter()
            .map(|(e, _)| e)
            .filter(|&e| self.active_in_hierarchy(e))
            .collect();
        self.sort_in_hierarchy_order(&mut found);
        found
    }

    /// Moves `e` under `parent` (`None`: to the roots) at `index` among its new siblings (the
    /// end when `None`), keeping where it is in the world. Refuses to put an entity under
    /// itself or its own descendants.
    pub fn set_parent(&mut self, e: Entity, parent: Option<Entity>, index: Option<usize>) -> bool {
        if !self.world.contains(e) {
            return false;
        }
        if let Some(p) = parent
            && (!self.world.contains(p) || self.is_ancestor(e, p))
        {
            return false;
        }
        let world_matrix = self.global_matrix(e);
        let old_parent = self.parent(e);
        // Where it was among its old siblings, for moves within the same parent.
        let old_index = self.siblings(old_parent).iter().position(|&s| s == e);
        self.detach(e);
        let index = match (index, old_index) {
            (Some(i), Some(old)) if old_parent == parent && i > old => Some(i - 1),
            (i, _) => i,
        };
        self.attach(e, parent, index);
        // Same place in the world under the new parent.
        let parent_matrix = parent.map_or(Mat4::IDENTITY, |p| self.global_matrix(p));
        let finite = |m: Mat4| {
            let (scale, rotation, position) = m.to_scale_rotation_translation();
            (scale.is_finite() && rotation.is_finite() && position.is_finite()).then_some(
                Transform {
                    position,
                    rotation,
                    scale,
                },
            )
        };
        // A parent squashed flat (a zero scale) can't be undone: then only its turn and place
        // are, and the child keeps its own size.
        let local = finite(parent_matrix.inverse() * world_matrix).or_else(|| {
            let rigid = parent.map_or(Mat4::IDENTITY, |p| self.rigid_matrix(p));
            finite(rigid.inverse() * world_matrix).map(|t| Transform {
                scale: self.transform(e).scale,
                ..t
            })
        });
        if let Some(t) = local {
            self.set_transform(e, t);
        }
        true
    }

    /// `e`'s world matrix without anyone's scale: its and its ancestors' turns and places.
    fn rigid_matrix(&self, e: Entity) -> Mat4 {
        self.ancestors_and_self(e).fold(Mat4::IDENTITY, |m, a| {
            let t = self.transform(a);
            Mat4::from_rotation_translation(t.rotation, t.position) * m
        })
    }

    /// Removes `e` and everything under it.
    pub fn despawn(&mut self, e: Entity) {
        if !self.world.contains(e) {
            return;
        }
        self.detach(e);
        self.structure = next_structure();
        let mut stack = vec![e];
        while let Some(cur) = stack.pop() {
            stack.extend(self.children(cur));
            let id = self.id(cur);
            self.ids.remove(&id);
            let _ = self.world.despawn(cur);
        }
    }

    /// A copy of `e` and everything under it, placed right after `e`. Returns the copy.
    pub fn duplicate(&mut self, e: Entity) -> Option<Entity> {
        if !self.world.contains(e) {
            return None;
        }
        let parent = self.parent(e);
        let index = self
            .siblings(parent)
            .iter()
            .position(|&s| s == e)
            .map(|i| i + 1);
        let mut map = HashMap::new();
        let copy = self.copy_tree(e, parent, index, &mut map);
        let made: Vec<Entity> = self.subtree(copy);
        self.remap_refs(&map, &made);
        Some(copy)
    }

    fn copy_tree(
        &mut self,
        from: Entity,
        parent: Option<Entity>,
        index: Option<usize>,
        map: &mut HashMap<EntityId, EntityId>,
    ) -> Entity {
        let name = self.name(from);
        let id = self.new_id();
        map.insert(self.id(from), id);
        let to = self.world.spawn((Name(name), id));
        self.ids.insert(id, to);
        for info in registry::components() {
            info.copy(&mut self.world, from, to);
        }
        if !self.is_active(from) {
            let _ = self.world.insert_one(to, Inactive);
        }
        let (tag, layer, statics) = (self.tag(from), self.layer(from), self.statics(from));
        self.set_tag(to, &tag);
        self.set_layer(to, layer);
        self.set_statics(to, statics);
        self.attach(to, parent, index);
        for child in self.children(from) {
            self.copy_tree(child, Some(to), None, map);
        }
        to
    }

    /// Moves `roots` and everything under them into `to`, as its last roots: every component
    /// and id goes with them (what lives on across a scene change). Returns them in `to`.
    /// An entity of `to` that has the id of one coming in (the same scene loaded again) gets a
    /// new id, and what in `to` referred to it refers to the new one: both are there, each
    /// found by its own id.
    pub fn move_into(&mut self, roots: &[Entity], to: &mut Scene) -> Vec<Entity> {
        let coming: std::collections::HashSet<EntityId> = roots
            .iter()
            .filter(|&&r| self.world.contains(r))
            .flat_map(|&r| self.subtree(r))
            .map(|e| self.id(e))
            .collect();
        let mut renamed: HashMap<EntityId, EntityId> = HashMap::new();
        for &id in &coming {
            let Some(e) = to.entity(id) else {
                continue;
            };
            let new = loop {
                let new = to.new_id();
                if !coming.contains(&new) {
                    break new;
                }
            };
            to.ids.remove(&id);
            to.ids.insert(new, e);
            if let Ok(mut c) = to.world.get::<&mut EntityId>(e) {
                *c = new;
            }
            renamed.insert(id, new);
        }
        if !renamed.is_empty() {
            let all = to.walk();
            to.remap_refs(&renamed, &all);
        }
        let mut moved = Vec::new();
        for &root in roots {
            if !self.world.contains(root) {
                continue;
            }
            let tree = self.subtree(root);
            let parents: Vec<Option<Entity>> = tree
                .iter()
                .map(|&e| if e == root { None } else { self.parent(e) })
                .collect();
            self.detach(root);
            let mut map: HashMap<Entity, Entity> = HashMap::new();
            for (&e, parent) in tree.iter().zip(parents) {
                let id = self.id(e);
                let _ = self.world.remove_one::<Parent>(e);
                let _ = self.world.remove_one::<Children>(e);
                self.ids.remove(&id);
                let Ok(taken) = self.world.take(e) else {
                    continue;
                };
                let ne = to.world.spawn(taken);
                to.ids.insert(id, ne);
                map.insert(e, ne);
                to.attach(ne, parent.and_then(|p| map.get(&p).copied()), None);
                if e == root {
                    moved.push(ne);
                }
            }
        }
        self.structure = next_structure();
        moved
    }

    /// The topmost entity above `e` (or `e`).
    pub fn root_of(&self, e: Entity) -> Entity {
        self.ancestors_and_self(e).last().unwrap_or(e)
    }

    /// The matrix from `e`'s local space to the world.
    pub fn global_matrix(&self, e: Entity) -> Mat4 {
        let mut m = self.transform(e).matrix();
        let mut cur = self.parent(e);
        while let Some(p) = cur {
            m = self.transform(p).matrix() * m;
            cur = self.parent(p);
        }
        m
    }

    /// The first enabled camera on an active entity, in hierarchy order: the one the Game view
    /// looks through.
    pub fn main_camera(&self) -> Option<Entity> {
        self.active_with::<Camera>()
            .into_iter()
            .find(|&e| self.world.get::<&Camera>(e).is_ok_and(|c| c.enabled))
    }

    /// The first directional light: its direction (where it shines) and colour × intensity.
    pub fn sun(&self) -> Option<(Vec3, Vec3)> {
        self.active_with::<Light>().into_iter().find_map(|e| {
            let light = self.get::<Light>(e)?;
            let on = light.enabled && self.active_in_hierarchy(e);
            (on && light.kind == LightKind::Directional).then(|| {
                let dir = self
                    .global_matrix(e)
                    .transform_vector3(Vec3::NEG_Z)
                    .normalize_or(Vec3::NEG_Y);
                (dir, Vec3::from(light.color.to_array()) * light.intensity)
            })
        })
    }

    /// `e` and everything under it, parents first.
    pub fn subtree(&self, e: Entity) -> Vec<Entity> {
        if !self.world.contains(e) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut stack = vec![e];
        while let Some(cur) = stack.pop() {
            out.push(cur);
            stack.extend(self.children(cur).into_iter().rev());
        }
        out
    }

    /// `e` as the undo history keeps it.
    pub fn state(&self, e: Entity) -> EntityState {
        let parent = self.parent(e);
        EntityState {
            name: self.name(e),
            active: self.is_active(e),
            tag: self.tag(e),
            layer: self.layer(e),
            statics: self.statics(e),
            parent: parent.map(|p| self.id(p)),
            index: self
                .siblings(parent)
                .iter()
                .position(|&s| s == e)
                .unwrap_or(0),
            components: registry::components()
                .iter()
                .filter_map(|info| info.save(&self.world, e))
                .collect(),
        }
    }

    /// Puts entities in the given states: `None` removes the entity, a state re-creates it
    /// under its id if it's gone. Entities not listed keep their place, so siblings come back
    /// in the same order.
    pub fn apply<'a>(
        &mut self,
        states: impl IntoIterator<Item = (EntityId, Option<&'a EntityState>)>,
    ) {
        let states: Vec<(EntityId, Option<&EntityState>)> = states.into_iter().collect();
        self.structure = next_structure();
        // Re-create the missing ones, as roots for now.
        for (id, state) in &states {
            if let Some(s) = state
                && self.entity(*id).is_none()
            {
                let e = self
                    .world
                    .spawn((Name(s.name.clone()), *id, Transform::default()));
                self.ids.insert(*id, e);
                self.roots.push(e);
            }
        }
        // Names and components.
        let mut placed = Vec::new();
        for (id, state) in &states {
            let (Some(s), Some(e)) = (state, self.entity(*id)) else {
                continue;
            };
            self.set_name(e, &s.name);
            self.set_active(e, s.active);
            self.set_tag(e, &s.tag);
            self.set_layer(e, s.layer);
            self.set_statics(e, s.statics);
            for info in registry::components() {
                info.remove(&mut self.world, e);
            }
            for c in &s.components {
                c.clone().insert(&mut self.world, e);
            }
            placed.push((e, s.parent.and_then(|p| self.entity(p)), s.index));
        }
        // Places: out of the hierarchy, then back in, lower indices first so each lands where
        // it was among the siblings that didn't move.
        for &(e, _, _) in &placed {
            self.detach(e);
        }
        placed.sort_by_key(|&(_, _, index)| index);
        for (e, parent, index) in placed {
            let parent = parent.filter(|&p| p != e && !self.is_ancestor(e, p));
            self.attach(e, parent, Some(index));
        }
        // Removals last: what moved out from under a removed entity has moved already.
        for (id, state) in &states {
            if state.is_none()
                && let Some(e) = self.entity(*id)
            {
                self.despawn(e);
            }
        }
    }

    fn siblings(&self, parent: Option<Entity>) -> Vec<Entity> {
        match parent {
            Some(p) => self.children(p),
            None => self.roots.clone(),
        }
    }

    /// Puts `e` (which has no parent) among `parent`'s children or the roots.
    fn attach(&mut self, e: Entity, parent: Option<Entity>, index: Option<usize>) {
        self.structure = next_structure();
        let insert = |list: &mut Vec<Entity>| {
            let i = index.unwrap_or(list.len()).min(list.len());
            list.insert(i, e);
        };
        match parent {
            Some(p) => {
                if let Ok(mut c) = self.world.get::<&mut Children>(p) {
                    insert(&mut c.0);
                } else {
                    let _ = self.world.insert_one(p, Children(vec![e]));
                }
                let _ = self.world.insert_one(e, Parent(p));
            }
            None => insert(&mut self.roots),
        }
    }

    /// Takes `e` out of its parent's children (or the roots).
    fn detach(&mut self, e: Entity) {
        self.structure = next_structure();
        match self.parent(e) {
            Some(p) => {
                if let Ok(mut c) = self.world.get::<&mut Children>(p) {
                    c.0.retain(|&x| x != e);
                }
                let _ = self.world.remove_one::<Parent>(e);
            }
            None => self.roots.retain(|&x| x != e),
        }
    }
}

/// A random number from 1 to 2⁵³ − 1 (the standard library's randomly keyed hasher, over a
/// counter and the time).
fn random_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    h.write_u128(now);
    (h.finish() & ((1 << 53) - 1)).max(1)
}

/// Scene data as the RON text of a `.uscene` file.
pub fn data_to_ron(data: &SceneData) -> Result<String, String> {
    let config = ron::ser::PrettyConfig::new()
        .struct_names(false)
        .indentor("  ".to_owned());
    ron::ser::to_string_pretty(data, config).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A car (anti-roll bar between its wheels, a joint, a rig reaching for a handle, a head
    /// looking at it, a badge stuck to its body, a button calling a script on it): its copy's
    /// components all point at the copy's own entities; what's outside stays as it was.
    #[test]
    fn copies_follow_every_reference_they_hold() {
        use components::{EventCall, Joint, UiButton};
        use deform::SurfaceAttachment;
        use rig::{LookAt, TwoBoneIk};
        use wheel::AntiRollBar;
        let mut s = Scene::new("t");
        let car = s.spawn("Car", None);
        let left = s.spawn("Wheel L", Some(car));
        let right = s.spawn("Wheel R", Some(car));
        let badge = s.spawn("Badge", Some(car));
        let outside = s.spawn("Garage", None);
        let (l, r, c, o) = (s.id(left), s.id(right), s.id(car), s.id(outside));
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
                connected: l,
                ..Default::default()
            },
        );
        s.insert(
            car,
            TwoBoneIk {
                target: r,
                hint: o,
                ..Default::default()
            },
        );
        s.insert(
            left,
            LookAt {
                target: c,
                ..Default::default()
            },
        );
        s.insert(
            badge,
            SurfaceAttachment {
                target: c,
                ..Default::default()
            },
        );
        s.insert(
            right,
            UiButton {
                on_click: vec![EventCall {
                    target: c,
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let Some(dup) = s.duplicate(car) else {
            unreachable!("the car exists");
        };
        let kids = s.children(dup);
        let (l2, r2, c2) = (s.id(kids[0]), s.id(kids[1]), s.id(dup));
        assert_eq!(
            s.get::<AntiRollBar>(dup).map(|b| (b.left, b.right)),
            Some((l2, r2))
        );
        assert_eq!(s.get::<Joint>(dup).map(|j| j.connected), Some(l2));
        assert_eq!(
            s.get::<TwoBoneIk>(dup).map(|k| (k.target, k.hint)),
            Some((r2, o))
        );
        assert_eq!(s.get::<LookAt>(kids[0]).map(|k| k.target), Some(c2));
        assert_eq!(
            s.get::<SurfaceAttachment>(kids[2]).map(|a| a.target),
            Some(c2)
        );
        assert_eq!(
            s.get::<UiButton>(kids[1]).map(|b| b.on_click[0].target),
            Some(c2)
        );
        // The original keeps its own.
        assert_eq!(
            s.get::<AntiRollBar>(car).map(|b| (b.left, b.right)),
            Some((l, r))
        );
    }

    /// Put under a parent squashed to a zero scale, an entity keeps a finite place, turn and
    /// size (the parent's own can't be undone): no NaN reaches what's drawn or simulated.
    #[test]
    fn parenting_under_a_zero_scale_stays_finite() {
        let mut s = Scene::new("t");
        let flat = s.spawn("Flat", None);
        s.set_transform(
            flat,
            Transform {
                position: Vec3::new(1.0, 2.0, 3.0),
                rotation: Quat::from_rotation_y(0.5),
                scale: Vec3::new(1.0, 0.0, 1.0),
            },
        );
        let child = s.spawn("Child", None);
        s.set_transform(
            child,
            Transform {
                position: Vec3::new(4.0, 5.0, 6.0),
                rotation: Quat::IDENTITY,
                scale: Vec3::splat(2.0),
            },
        );
        assert!(s.set_parent(child, Some(flat), None));
        let t = s.transform(child);
        assert!(
            t.position.is_finite() && t.rotation.is_finite() && t.scale.is_finite(),
            "{t:?}"
        );
        assert_eq!(t.scale, Vec3::splat(2.0), "its own size");
        // Its place relative to the parent's turn and place.
        let back = Quat::from_rotation_y(0.5).inverse()
            * (Vec3::new(4.0, 5.0, 6.0) - Vec3::new(1.0, 2.0, 3.0));
        assert!((t.position - back).length() < 1e-4, "{t:?}");
        assert!(s.global_matrix(child).is_finite());
        // Taken out again: still finite.
        assert!(s.set_parent(child, None, None));
        let t = s.transform(child);
        assert!(t.position.is_finite() && t.rotation.is_finite() && t.scale.is_finite());
    }

    /// What lives on across a scene change moves into a scene with an entity of the same id
    /// (the same scene loaded again): the newcomer keeps its id, the scene's own entity gets a
    /// new one, and what pointed at it there (a script's field, a joint) follows it. Both are
    /// found by their ids.
    #[test]
    fn moving_in_an_id_the_scene_has_gives_its_entity_a_new_one() {
        use crate::components::{Joint, ScriptField, ScriptRef, ScriptSlot, ScriptValue, Scripts};
        let level = |name: &str| {
            let mut s = Scene::new(name);
            let music = s.spawn("Music", None);
            let player = s.spawn("Player", None);
            let id = s.id(music);
            let mut slot = ScriptSlot::new(ScriptRef::new("follow"));
            slot.fields.push(ScriptField {
                name: "target".into(),
                value: ScriptValue::Entity(Some(id)),
            });
            s.insert(player, Scripts { slots: vec![slot] });
            s.insert(
                player,
                Joint {
                    connected: id,
                    ..Default::default()
                },
            );
            s
        };
        let mut old = level("old");
        let data = old.to_data();
        let mut next = Scene::from_data("next", &data);
        let Some(music) = old.find("Music") else {
            unreachable!()
        };
        let id = old.id(music);
        let moved = old.move_into(&[music], &mut next);
        assert_eq!(moved.len(), 1);
        assert_eq!(next.id(moved[0]), id, "what lives on keeps its id");
        assert_eq!(next.entity(id), Some(moved[0]));
        let theirs: Vec<Entity> = next
            .walk()
            .into_iter()
            .filter(|&e| next.name(e) == "Music" && e != moved[0])
            .collect();
        assert_eq!(theirs.len(), 1, "the scene's own Music is still there");
        let new_id = next.id(theirs[0]);
        assert_ne!(new_id, id);
        assert_eq!(
            next.entity(new_id),
            Some(theirs[0]),
            "and found by its new id"
        );
        let Some(player) = next.find("Player") else {
            unreachable!()
        };
        let field = next
            .get::<Scripts>(player)
            .and_then(|s| s.slots[0].field("target").cloned());
        assert_eq!(field, Some(ScriptValue::Entity(Some(new_id))));
        assert_eq!(next.get::<Joint>(player).map(|j| j.connected), Some(new_id));
        assert_eq!(next.walk().len(), 3);
    }

    /// A file giving one id to two entities (a bad merge): both are there, the first with the
    /// id, the second with a new one.
    #[test]
    fn an_id_given_twice_in_a_file_is_the_first_entitys() {
        let mut s = Scene::new("t");
        let a = s.spawn("A", None);
        s.spawn("B", None);
        let mut data = s.to_data();
        let id = s.id(a);
        data.entities[1].id = id;
        let back = Scene::from_data("t", &data);
        assert_eq!(back.walk().len(), 2);
        let (Some(a), Some(b)) = (back.find("A"), back.find("B")) else {
            unreachable!()
        };
        assert_eq!(back.entity(id), Some(a));
        assert_ne!(back.id(b), id);
        assert_eq!(back.entity(back.id(b)), Some(b));
    }

    /// Copies' joints tie them to the copies of the bodies they were tied to.
    #[test]
    fn pasted_joints_tie_to_the_copies() {
        use crate::components::Joint;
        let mut s = Scene::new("t");
        let root = s.spawn("Ragdoll", None);
        let arm = s.spawn("Arm", Some(root));
        let id = s.id(root);
        s.insert(
            arm,
            Joint {
                connected: id,
                ..Default::default()
            },
        );
        let data = s.copy(&[root]);
        let (tops, made) = s.paste_mapped(&data, None, None);
        let new_root = s.id(tops[0]);
        let Some(&new_arm) = made.get(&s.id(arm)) else {
            unreachable!()
        };
        assert_eq!(s.get::<Joint>(new_arm).map(|j| j.connected), Some(new_root));
        let Some(dup) = s.duplicate(root) else {
            unreachable!()
        };
        let dup_arm = s.children(dup)[0];
        assert_eq!(
            s.get::<Joint>(dup_arm).map(|j| j.connected),
            Some(s.id(dup))
        );
        assert_eq!(s.get::<Joint>(arm).map(|j| j.connected), Some(id));
    }

    /// Copies' renderers read their probes at the copies of their anchors; an anchor outside
    /// what was copied stays the same.
    #[test]
    fn pasted_renderers_keep_their_probe_anchors() {
        let mut s = Scene::new("t");
        let root = s.spawn("Ring", None);
        let cell = s.spawn("Cell", Some(root));
        let outside = s.spawn("Hall", None);
        let anchored = |s: &mut Scene, e, to| {
            let id = s.id(to);
            s.insert(
                e,
                MeshRenderer {
                    probe_anchor: id,
                    ..Default::default()
                },
            );
        };
        anchored(&mut s, cell, root);
        anchored(&mut s, root, outside);
        let anchor = |s: &Scene, e| s.get::<MeshRenderer>(e).map(|r| r.probe_anchor);
        let Some(dup) = s.duplicate(root) else {
            unreachable!()
        };
        let dup_cell = s.children(dup)[0];
        assert_eq!(anchor(&s, dup_cell), Some(s.id(dup)));
        assert_eq!(anchor(&s, dup), Some(s.id(outside)));
        assert_eq!(anchor(&s, cell), Some(s.id(root)));
    }

    /// A file may list children before their parents (other tools write them so): they're
    /// still put under them, siblings in the file's order; a parent loop is broken, not
    /// followed.
    #[test]
    fn parents_may_come_after_their_children_in_the_file() {
        let mut s = Scene::new("t");
        let parent = s.spawn("Parent", None);
        let a = s.spawn("A", Some(parent));
        let b = s.spawn("B", Some(parent));
        s.spawn("Grandchild", Some(a));
        let mut data = s.to_data();
        data.entities.reverse();
        let back = Scene::from_data("t", &data);
        let find = |n: &str| back.find(n).unwrap_or_else(|| unreachable!("{n}"));
        let names = |es: Vec<Entity>| es.into_iter().map(|e| back.name(e)).collect::<Vec<_>>();
        assert_eq!(names(back.roots().to_vec()), ["Parent"]);
        assert_eq!(names(back.children(find("A"))), ["Grandchild"]);
        // Reversed in the file, so reversed here.
        assert_eq!(names(back.children(find("Parent"))), ["B", "A"]);
        // A and B each other's parent: one of them is a root.
        let mut looped = s.to_data();
        let (ia, ib) = (s.id(a), s.id(b));
        for ed in &mut looped.entities {
            if ed.id == ia {
                ed.parent = Some(ib);
            } else if ed.id == ib {
                ed.parent = Some(ia);
            }
        }
        let back = Scene::from_data("t", &looped);
        let roots = names(back.roots().to_vec());
        assert!(
            roots.contains(&"A".to_owned()) || roots.contains(&"B".to_owned()),
            "{roots:?}"
        );
        assert_eq!(back.walk().len(), 4, "everything once");
    }

    /// One walk gives every entity's world matrix and activity, as climbing its parents
    /// Entities found by a component come in the order walking the pass gives them: active
    /// ones only, each once, however they were found.
    #[test]
    fn entities_found_by_component_keep_the_hierarchy_order() {
        use crate::components::Light;
        let mut s = Scene::new("t");
        let mut lit = Vec::new();
        let mut parents = Vec::new();
        for i in 0..6 {
            let p = s.spawn("P", None);
            parents.push(p);
            for j in 0..4 {
                let e = s.spawn("E", Some(p));
                if (i + j) % 2 == 0 {
                    s.insert(e, Light::default());
                    lit.push(e);
                }
            }
        }
        // Moved about (hierarchy order isn't the order they were made in), one turned off.
        s.set_parent(parents[4], Some(parents[1]), Some(0));
        s.set_active(parents[2], false);
        let pass = s.world_pass();
        let walked: Vec<Entity> = pass
            .active_entities()
            .filter(|&e| s.get_ref::<Light>(e).is_some())
            .collect();
        assert_eq!(s.pass_with::<Light>(&pass), walked);
        assert_eq!(s.active_with::<Light>(), walked);
        assert!(walked.len() < lit.len(), "those turned off are left out");
        // Found twice, or in any order: the same.
        let mut twice: Vec<Entity> = lit.iter().rev().chain(&lit).copied().collect();
        twice.swap(0, 3);
        assert_eq!(pass.active_in_order(twice.into_iter()), walked);
    }

    /// does; the structure's number changes with the hierarchy and names, not with moves.
    #[test]
    fn world_passes_match_each_entity_and_structure_follows_the_hierarchy() {
        let mut s = Scene::new("t");
        let a = s.spawn("A", None);
        let b = s.spawn("B", Some(a));
        let c = s.spawn("C", Some(b));
        let d = s.spawn("D", None);
        for (e, x) in [(a, 1.0), (b, 2.0), (c, 3.0), (d, -1.0)] {
            s.set_transform(
                e,
                Transform {
                    position: Vec3::new(x, 0.0, 0.0),
                    rotation: glam::Quat::from_rotation_y(x),
                    scale: Vec3::splat(1.5),
                },
            );
        }
        s.set_active(b, false);
        let pass = s.world_pass();
        assert_eq!(pass.order, s.walk());
        for e in [a, b, c, d] {
            assert!(pass.matrix(e).abs_diff_eq(s.global_matrix(e), 1e-5));
            assert_eq!(pass.active(e), s.active_in_hierarchy(e));
        }
        assert_eq!(pass.active_entities().collect::<Vec<_>>(), vec![a, d]);
        // An entity gone, and another in its place (the same id, a later generation): the
        // pass knows only the one it saw.
        s.despawn(d);
        let f = s.spawn("F", None);
        assert_eq!(f.id(), d.id());
        assert!(!pass.active(f) && pass.matrix(f) == Mat4::IDENTITY);
        assert!(pass.active(d));
        let pass = s.world_pass();
        assert!(pass.active(f) && !pass.active(d));
        // By entity, quickly: each its own.
        let set: EntitySet = [a, b, c, f].into_iter().collect();
        assert_eq!(set.len(), 4);
        assert!(set.contains(&c) && !set.contains(&d));
        let mut last = s.structure();
        let mut changed = |s: &Scene, what: &str| {
            assert_ne!(s.structure(), last, "{what}");
            last = s.structure();
        };
        s.set_name(c, "C2");
        changed(&s, "renamed");
        s.set_parent(c, Some(f), None);
        changed(&s, "moved");
        let e = s.spawn("E", Some(c));
        changed(&s, "spawned");
        s.despawn(e);
        changed(&s, "despawned");
        s.set_transform(a, Transform::default());
        s.set_active(a, true);
        s.insert(a, crate::components::Light::default());
        assert!(s.remove::<crate::components::Light>(a).is_some());
        assert!(s.remove::<crate::components::Light>(a).is_none());
        assert_eq!(
            s.structure(),
            last,
            "moves, switches and components keep it"
        );
        assert_ne!(Scene::new("x").structure(), Scene::new("y").structure());
    }

    #[test]
    fn tags_and_layers_are_saved_copied_found_and_undone() {
        let mut s = Scene::new("t");
        let a = s.spawn("A", None);
        let b = s.spawn("B", None);
        assert_eq!((s.tag(a), s.layer(a)), ("Untagged".to_owned(), 0));
        s.set_tag(a, "Player");
        s.set_layer(a, 9);
        s.set_layer(b, 200);
        assert_eq!(s.layer(b), 31, "layers stop at 31");
        assert_eq!(s.with_tag("Player"), vec![a]);
        // Saved only when set, and read back.
        let text = s.to_ron().unwrap_or_default();
        assert!(text.contains("tag: \"Player\"") && text.contains("layer: 9"));
        let back = Scene::from_ron("t", &text).unwrap_or_else(|_| Scene::new("x"));
        let Some(a2) = back.find("A") else {
            unreachable!()
        };
        assert_eq!((back.tag(a2), back.layer(a2)), ("Player".to_owned(), 9));
        // Copies keep them.
        let copy = s.duplicate(a);
        assert_eq!(copy.map(|c| s.tag(c)), Some("Player".to_owned()));
        // States carry them, for undo.
        let before = s.state(a);
        s.set_tag(a, "Untagged");
        s.apply([(s.id(a), Some(&before))]);
        assert_eq!(s.tag(a), "Player");
        // Untagged and layer 0 are the same as nothing.
        s.set_tag(a, "Untagged");
        s.set_layer(a, 0);
        assert!(!s.has::<components::Tag>(a) && !s.has::<components::Layer>(a));
    }

    /// Entities with a component, active, in hierarchy order: found by a query, ordered as a
    /// walk would have them, again after the hierarchy changes.
    /// An entity put elsewhere in the world pass takes its descendants with it, each where
    /// its Transform puts it; what isn't under it stays.
    #[test]
    fn world_pass_matrices_carry_children() {
        let mut scene = Scene::new("t");
        let a = scene.spawn("A", None);
        let child = scene.spawn("Child", Some(a));
        let grandchild = scene.spawn("Grandchild", Some(child));
        let other = scene.spawn("Other", None);
        scene.set_transform(child, Transform::from_position(Vec3::X));
        scene.set_transform(grandchild, Transform::from_position(Vec3::Y));
        scene.set_transform(other, Transform::from_position(Vec3::Z));
        let mut pass = scene.world_pass();
        pass.set_matrix(&scene, a, Mat4::from_translation(Vec3::splat(10.0)));
        let at = |e: Entity| pass.matrix(e).w_axis.truncate();
        assert_eq!(at(a), Vec3::splat(10.0));
        assert_eq!(at(child), Vec3::new(11.0, 10.0, 10.0));
        assert_eq!(at(grandchild), Vec3::new(11.0, 11.0, 10.0));
        assert_eq!(at(other), Vec3::Z);
    }

    #[test]
    fn active_with_finds_entities_in_hierarchy_order() {
        let mut s = Scene::new("t");
        let a = s.spawn("A", None);
        let b = s.spawn("B", Some(a));
        let c = s.spawn("C", None);
        let d = s.spawn("D", Some(c));
        // Given out of order, so a query's order isn't the hierarchy's.
        for e in [d, b, c] {
            s.insert(e, components::Layer(1));
        }
        assert_eq!(s.active_with::<components::Layer>(), vec![b, c, d]);
        s.set_active(c, false);
        assert_eq!(
            s.active_with::<components::Layer>(),
            vec![b],
            "under an inactive parent"
        );
        s.set_active(c, true);
        s.set_parent(b, Some(d), None);
        assert_eq!(
            s.active_with::<components::Layer>(),
            vec![c, d, b],
            "moved: in order again"
        );
        let mut list = vec![b, a, d];
        s.sort_in_hierarchy_order(&mut list);
        assert_eq!(list, vec![a, d, b]);
    }

    /// Static flags are kept as tags and layers are: saved only when set, copied, undone, and
    /// read from the command line's words.
    #[test]
    fn static_flags_are_saved_copied_and_undone() {
        use components::StaticFlags;
        let mut s = Scene::new("t");
        let a = s.spawn("A", None);
        assert!(!s.statics(a).any());
        let text = s.to_ron().unwrap_or_default();
        assert!(
            !text.contains("static"),
            "nothing written for nothing promised"
        );
        let f = StaticFlags {
            batching: true,
            occludee: true,
            ..StaticFlags::default()
        };
        s.set_statics(a, f);
        let text = s.to_ron().unwrap_or_default();
        assert!(
            text.contains("static: (") && text.contains("batching: true"),
            "{text}"
        );
        let back = Scene::from_ron("t", &text).unwrap_or_else(|_| Scene::new("x"));
        assert_eq!(back.find("A").map(|e| back.statics(e)), Some(f));
        assert_eq!(s.duplicate(a).map(|c| s.statics(c)), Some(f));
        let before = s.state(a);
        s.set_statics(a, StaticFlags::ALL);
        assert_eq!(s.statics(a), StaticFlags::ALL);
        s.apply([(s.id(a), Some(&before))]);
        assert_eq!(s.statics(a), f);
        s.set_statics(a, StaticFlags::default());
        assert!(!s.has::<StaticFlags>(a));
        assert_eq!(
            StaticFlags::parse("batching, Occluder"),
            Ok(StaticFlags {
                batching: true,
                occluder: true,
                occludee: false,
                lightmap: false,
            })
        );
        assert_eq!(
            StaticFlags::parse("lightmap").map(|f| f.lightmap && !f.batching),
            Ok(true)
        );
        assert_eq!(StaticFlags::parse("all"), Ok(StaticFlags::ALL));
        assert_eq!(StaticFlags::parse("none"), Ok(StaticFlags::default()));
        assert!(StaticFlags::parse("navigation").is_err());
    }

    #[test]
    fn saving_and_loading_keeps_everything() {
        let mut s = Scene::default_3d("Sample");
        let (Some(cube), Some(ground)) = (s.find("Cube"), s.find("Ground")) else {
            unreachable!("the default scene has them");
        };
        s.set_parent(cube, Some(ground), None);
        let loaded = s.to_ron().and_then(|text| Scene::from_ron("Sample", &text));
        let Ok(mut loaded) = loaded else {
            unreachable!("{:?}", loaded.err());
        };
        assert_eq!(loaded.to_data(), s.to_data());
        // Ids survive, and new ones don't collide with them.
        let cube_again = loaded.entity(s.id(cube));
        assert_eq!(cube_again.map(|e| loaded.name(e)).as_deref(), Some("Cube"));
        let fresh = loaded.spawn("New", None);
        assert!(
            s.to_data()
                .entities
                .iter()
                .all(|e| e.id != loaded.id(fresh))
        );
    }

    fn names(scene: &Scene, list: &[Entity]) -> Vec<String> {
        list.iter().map(|&e| scene.name(e)).collect()
    }

    #[test]
    fn spawn_keeps_order() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let b = s.spawn("b", None);
        let c = s.spawn("c", Some(a));
        assert_eq!(s.roots(), &[a, b]);
        assert_eq!(s.children(a), vec![c]);
        assert_eq!(s.parent(c), Some(a));
        assert_eq!(names(&s, &s.walk()), ["a", "c", "b"]);
    }

    /// find takes the first of a name in hierarchy order (a child before a later root); the
    /// active walk leaves out what's switched off and what's under it, as asking each
    /// entity would.
    #[test]
    fn find_and_walk_active_follow_hierarchy_order() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let b = s.spawn("twin", None);
        let c = s.spawn("twin", Some(a));
        let off = s.spawn("off", Some(a));
        let under = s.spawn("under", Some(off));
        let d = s.spawn("d", None);
        s.set_active(off, false);
        assert_eq!(s.find("twin"), Some(c));
        assert_eq!(s.find("under"), Some(under), "found switched off too");
        assert_eq!(s.find("none"), None);
        assert!(s.has_name(b, "twin") && !s.has_name(b, "twi"));
        assert_eq!(s.walk_active(), vec![a, c, b, d]);
        let asked: Vec<Entity> = s
            .walk()
            .into_iter()
            .filter(|&e| s.active_in_hierarchy(e))
            .collect();
        assert_eq!(s.walk_active(), asked);
    }

    #[test]
    fn reparent_refuses_cycles_and_keeps_world_position() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let b = s.spawn("b", Some(a));
        s.set_transform(a, Transform::from_position(Vec3::new(1.0, 0.0, 0.0)));
        s.set_transform(b, Transform::from_position(Vec3::new(0.0, 2.0, 0.0)));
        assert!(!s.set_parent(a, Some(b), None));
        assert!(!s.set_parent(a, Some(a), None));

        assert!(s.set_parent(b, None, Some(0)));
        assert_eq!(s.roots(), &[b, a]);
        assert!(!s.has_children(a));
        let p = s.transform(b).position;
        assert!(p.abs_diff_eq(Vec3::new(1.0, 2.0, 0.0), 1e-5));
    }

    #[test]
    fn moving_down_among_siblings_lands_where_dropped() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let b = s.spawn("b", None);
        let c = s.spawn("c", None);
        // Dropped before "c" (slot 2 counting "a" itself).
        assert!(s.set_parent(a, None, Some(2)));
        assert_eq!(s.roots(), &[b, a, c]);
    }

    #[test]
    fn despawn_takes_the_subtree() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let b = s.spawn("b", Some(a));
        let c = s.spawn("c", Some(b));
        let d = s.spawn("d", None);
        s.despawn(a);
        assert!(!s.contains(a) && !s.contains(b) && !s.contains(c));
        assert_eq!(s.roots(), &[d]);
    }

    #[test]
    fn duplicate_copies_components_and_children() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        s.insert(a, MeshRenderer::default());
        let _child = s.spawn("child", Some(a));
        let b = s.spawn("b", None);
        let copy = s.duplicate(a);
        let Some(copy) = copy else {
            unreachable!("a exists");
        };
        assert_eq!(s.roots(), &[a, copy, b]);
        assert!(s.has::<MeshRenderer>(copy));
        assert_eq!(names(&s, &s.children(copy)), ["child"]);
    }

    /// A copied menu's buttons call the functions of the copy's entities, not the
    /// original's; calls outside what's copied stay as they were.
    #[test]
    fn duplicates_call_their_own_copies() {
        use crate::components::{EventCall, UiButton};
        let mut s = Scene::new("t");
        let outside = s.spawn("Game", None);
        let menu = s.spawn("Menu", None);
        let button = s.spawn("Button", Some(menu));
        let call = |target| EventCall {
            target,
            function: "open".into(),
            ..Default::default()
        };
        let (menu_id, outside_id) = (s.id(menu), s.id(outside));
        s.insert(
            button,
            UiButton {
                on_click: vec![call(menu_id), call(outside_id)],
                ..Default::default()
            },
        );
        let Some(copy) = s.duplicate(menu) else {
            unreachable!("the menu exists");
        };
        let copied = s.children(copy)[0];
        let targets: Vec<EntityId> = s
            .get::<UiButton>(copied)
            .map(|b| b.on_click.iter().map(|c| c.target).collect())
            .unwrap_or_default();
        assert_eq!(targets, [s.id(copy), outside_id]);
        let original: Vec<EntityId> = s
            .get::<UiButton>(button)
            .map(|b| b.on_click.iter().map(|c| c.target).collect())
            .unwrap_or_default();
        assert_eq!(original, [menu_id, outside_id]);
    }

    #[test]
    fn copies_paste_with_new_ids_and_their_children() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let child = s.spawn("child", Some(a));
        s.insert(child, MeshRenderer::default());
        let b = s.spawn("b", None);
        // The child is under a: copying both takes it once.
        let clip = s.copy(&[child, a]);
        assert_eq!(clip.entities.len(), 2);
        let pasted = s.paste(&clip, None, Some(1));
        assert_eq!(pasted.len(), 1);
        let copy = pasted[0];
        assert_ne!(s.id(copy), s.id(a));
        assert_eq!(s.roots(), &[a, copy, b]);
        let kids = s.children(copy);
        assert_eq!(names(&s, &kids), ["child"]);
        assert!(s.has::<MeshRenderer>(kids[0]));
        // As a child of b.
        let under_b = s.paste(&clip, Some(b), None);
        assert_eq!(s.children(b), under_b);
    }

    #[test]
    fn copies_refer_to_each_other() {
        use components::{ScriptField, ScriptSlot, ScriptValue, Scripts};
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let target = s.spawn("target", Some(a));
        let outside = s.spawn("outside", None);
        let slot = ScriptSlot {
            fields: vec![
                ScriptField {
                    name: "inner".into(),
                    value: ScriptValue::Entity(Some(s.id(target))),
                },
                ScriptField {
                    name: "outer".into(),
                    value: ScriptValue::Entity(Some(s.id(outside))),
                },
            ],
            ..Default::default()
        };
        s.insert(a, Scripts { slots: vec![slot] });
        let check = |s: &Scene, copy: Entity| {
            let Some(scripts) = s.get::<Scripts>(copy) else {
                unreachable!("copied with its scripts");
            };
            let copied_target = s.children(copy)[0];
            assert_eq!(
                scripts.slots[0].field("inner"),
                Some(&ScriptValue::Entity(Some(s.id(copied_target))))
            );
            assert_eq!(
                scripts.slots[0].field("outer"),
                Some(&ScriptValue::Entity(Some(s.id(outside))))
            );
        };
        let Some(dup) = s.duplicate(a) else {
            unreachable!("a exists");
        };
        check(&s, dup);
        let clip = s.copy(&[a]);
        let pasted = s.paste(&clip, None, None);
        check(&s, pasted[0]);
    }

    #[test]
    fn inactive_entities_hide_their_subtree_and_survive_saving() {
        let mut s = Scene::default_3d("t");
        let (Some(cam), Some(ground)) = (s.find("Main Camera"), s.find("Ground")) else {
            unreachable!("the default scene has them");
        };
        let child = s.spawn("child", Some(ground));
        s.set_active(ground, false);
        assert!(!s.active_in_hierarchy(child) && s.is_active(child));
        let Ok(loaded) = s.to_ron().and_then(|t| Scene::from_ron("t", &t)) else {
            unreachable!("it saves and loads");
        };
        assert_eq!(loaded.to_data(), s.to_data());
        // An inactive camera doesn't render the game.
        s.set_active(cam, false);
        assert!(s.main_camera().is_none());
        s.set_active(cam, true);
        assert_eq!(s.main_camera(), Some(cam));
    }

    #[test]
    fn default_scene_has_a_camera_and_a_sun() {
        let s = Scene::default_3d("Sample");
        assert!(s.main_camera().is_some());
        let Some((dir, _)) = s.sun() else {
            unreachable!("default scene has a light");
        };
        assert!(dir.y < 0.0, "the sun shines downwards");
    }
}
