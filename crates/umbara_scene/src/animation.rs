//! Animation clips (`.uanim`): keyframed values of an entity's and its children's component
//! fields over time, sampled and applied by the [`Animation`](crate::components::Animation)
//! component's player.
//!
//! A track names an entity by its path from the animated one (`""` itself, `"Arm/Hand"` a
//! descendant by names) and a property as `Component.field` (`Transform.position`,
//! `Light.intensity`, `Mesh Renderer.texture`). Numbers, vectors and colours interpolate;
//! booleans and text (asset references: a sprite's textures) step from key to key.

use bevy_reflect::{GetPath, Reflect, ReflectMut};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::components::{Color, Rgba};
use crate::registry;
use crate::{Entity, Scene};

/// How a key's value goes to the next key's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Interpolation {
    #[default]
    Linear,
    /// Eases in and out (smoothstep).
    Smooth,
    /// Holds until the next key.
    Step,
}

/// A key's value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum KeyValue {
    Number(f32),
    /// A vector; for rotations, Euler angles in degrees (as the Inspector shows them).
    Vector(Vec3),
    Color(Color),
    Bool(bool),
    /// Text, or an asset's reference (a texture, a material…).
    Text(String),
    /// A rotation as a quaternion (imported animations: bones turn without Euler's flips).
    Rotation(Quat),
}

impl KeyValue {
    /// `self` moved towards `to` by `t` (0 to 1); values that don't interpolate step at 1.
    pub fn lerp(&self, to: &KeyValue, t: f32) -> KeyValue {
        match (self, to) {
            (KeyValue::Number(a), KeyValue::Number(b)) => KeyValue::Number(a + (b - a) * t),
            (KeyValue::Vector(a), KeyValue::Vector(b)) => KeyValue::Vector(a.lerp(*b, t)),
            (KeyValue::Rotation(a), KeyValue::Rotation(b)) => KeyValue::Rotation(a.slerp(*b, t)),
            (KeyValue::Color(a), KeyValue::Color(b)) => KeyValue::Color(Color::rgb(
                a.r + (b.r - a.r) * t,
                a.g + (b.g - a.g) * t,
                a.b + (b.b - a.b) * t,
            )),
            _ if t >= 1.0 => to.clone(),
            _ => self.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    /// Seconds from the clip's start.
    pub time: f32,
    pub value: KeyValue,
    /// How it goes to the next key.
    #[serde(default)]
    pub interpolation: Interpolation,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnimationTrack {
    /// The animated entity (`""`) or a descendant, by names: `"Arm/Hand"`.
    #[serde(default)]
    pub path: String,
    /// `Component.field.path`: `Transform.position`, `Light.color`, `UI Image.texture`.
    pub property: String,
    pub keys: Vec<Keyframe>,
}

/// A moment of a clip scripts hear about: `on_animation_event(name, value)` is called on
/// the animated entity's scripts when it plays past it (a footstep, a hit landing).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnimationEvent {
    /// Seconds from the clip's start.
    pub time: f32,
    pub name: String,
    /// Something for the script to go by ("left", a sound's name…).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

/// A bone's place and turn in its skeleton's rest pose (as the model has it), for clips
/// played on other skeletons (retargeting).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RestPose {
    pub path: String,
    pub position: Vec3,
    pub rotation: Quat,
}

/// An animation clip (`.uanim`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnimationClip {
    #[serde(default)]
    pub tracks: Vec<AnimationTrack>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<AnimationEvent>,
    /// The rest pose of the skeleton it was made for (a model's clips): what retargeting it
    /// to another goes by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rest: Vec<RestPose>,
}

impl AnimationClip {
    pub fn from_ron(text: &str) -> Result<AnimationClip, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }

    /// Its length in seconds: its last key's time (each track's keys in time order: its
    /// last's, not every key's, a long recording's are many).
    pub fn length(&self) -> f32 {
        self.tracks
            .iter()
            .filter_map(|t| t.keys.last())
            .map(|k| k.time)
            .fold(0.0, f32::max)
    }

    /// Its rest pose by path (position, rotation).
    pub fn rest_map(&self) -> std::collections::HashMap<String, (Vec3, Quat)> {
        self.rest
            .iter()
            .map(|r| (r.path.clone(), (r.position, r.rotation)))
            .collect()
    }

    /// Its values at `time`: (path, property, value) of each track.
    pub fn pose(&self, time: f32) -> Vec<(String, String, KeyValue)> {
        self.tracks
            .iter()
            .filter_map(|t| Some((t.path.clone(), t.property.clone(), t.sample(time)?)))
            .collect()
    }

    /// The events played past going from `from` seconds to `to` (after `from`, up to and at
    /// `to`); `wrapped`: round past its end (a loop), so those after `from` and those up to
    /// `to`. From before 0 (a start) includes those at 0.
    pub fn events_between(
        &self,
        from: f32,
        to: f32,
        wrapped: bool,
    ) -> impl Iterator<Item = &AnimationEvent> {
        self.events.iter().filter(move |e| {
            if wrapped {
                e.time > from || e.time <= to
            } else {
                e.time > from && e.time <= to
            }
        })
    }
}

impl AnimationTrack {
    /// Its value at `time` (seconds): the keys around it interpolated, the first before the
    /// first key and the last after the last.
    pub fn sample(&self, time: f32) -> Option<KeyValue> {
        let first = self.keys.first()?;
        if time <= first.time {
            return Some(first.value.clone());
        }
        // The first key after `time` (found by halves: a long recording has thousands), and
        // the one before it.
        let i = self.keys.partition_point(|k| k.time <= time);
        let (Some(a), Some(b)) = (self.keys.get(i.wrapping_sub(1)), self.keys.get(i)) else {
            return self.keys.last().map(|k| k.value.clone());
        };
        let span = (b.time - a.time).max(1e-6);
        let mut t = ((time - a.time) / span).clamp(0.0, 1.0);
        match a.interpolation {
            Interpolation::Linear => {}
            Interpolation::Smooth => t = t * t * (3.0 - 2.0 * t),
            Interpolation::Step => t = 0.0,
        }
        Some(a.value.lerp(&b.value, t))
    }

    /// Keeps its keys in time order.
    pub fn sort(&mut self) {
        self.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    }

    /// Puts `value` at `time`: in the key already there (within a millisecond), or in a new
    /// one with its neighbour's curve. Returns the key's index.
    pub fn set_key(&mut self, time: f32, value: KeyValue) -> usize {
        if let Some(i) = self.keys.iter().position(|k| (k.time - time).abs() < 1e-3) {
            self.keys[i].value = value;
            return i;
        }
        let interpolation = self
            .keys
            .iter()
            .rev()
            .find(|k| k.time < time)
            .or(self.keys.first())
            .map_or_else(
                || {
                    if matches!(value, KeyValue::Text(_) | KeyValue::Bool(_)) {
                        Interpolation::Step
                    } else {
                        Interpolation::Linear
                    }
                },
                |k| k.interpolation,
            );
        self.keys.push(Keyframe {
            time,
            value,
            interpolation,
        });
        self.sort();
        self.keys
            .iter()
            .position(|k| (k.time - time).abs() < 1e-6)
            .unwrap_or(0)
    }
}

/// A field's value as a key holds it (rotations as Euler angles in degrees).
fn get_field(value: &dyn Reflect, path: &str) -> Option<KeyValue> {
    let field = value.reflect_path(path).ok()?;
    if let Some(f) = field.try_downcast_ref::<f32>() {
        return Some(KeyValue::Number(*f));
    }
    if let Some(v) = field.try_downcast_ref::<Vec3>() {
        return Some(KeyValue::Vector(*v));
    }
    if let Some(q) = field.try_downcast_ref::<Quat>() {
        let (y, x, z) = q.to_euler(glam::EulerRot::YXZ);
        return Some(KeyValue::Vector(
            Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI),
        ));
    }
    if let Some(v) = field.try_downcast_ref::<glam::Vec2>() {
        return Some(KeyValue::Vector(v.extend(0.0)));
    }
    if let Some(c) = field.try_downcast_ref::<Color>() {
        return Some(KeyValue::Color(*c));
    }
    // A colour with its opacity: its colour (`color.a` animates the opacity).
    if let Some(c) = field.try_downcast_ref::<Rgba>() {
        return Some(KeyValue::Color(c.color()));
    }
    if let Some(b) = field.try_downcast_ref::<bool>() {
        return Some(KeyValue::Bool(*b));
    }
    if let Some(s) = field.try_downcast_ref::<String>() {
        return Some(KeyValue::Text(s.clone()));
    }
    if let bevy_reflect::ReflectRef::TupleStruct(ts) = field.reflect_ref()
        && let Some(s) = ts.field(0).and_then(|f| f.try_downcast_ref::<String>())
    {
        return Some(KeyValue::Text(s.clone()));
    }
    None
}

/// The value `track`'s property has now on `root` (or its descendant), as a key would hold it.
pub fn read(scene: &Scene, root: Entity, track: &AnimationTrack) -> Option<KeyValue> {
    let e = find_path(scene, root, &track.path)?;
    let (component, field) = track.property.split_once('.')?;
    let info = registry::component(component)?;
    let mut out = None;
    info.edit(scene.world(), e, &mut |c| out = get_field(c, field));
    out
}

/// Whether two values are the same, within what dragging and Euler angles leave behind.
pub fn same(a: &KeyValue, b: &KeyValue) -> bool {
    match (a, b) {
        (KeyValue::Number(x), KeyValue::Number(y)) => (x - y).abs() < 1e-4,
        (KeyValue::Vector(x), KeyValue::Vector(y)) => x.abs_diff_eq(*y, 1e-3),
        (KeyValue::Color(x), KeyValue::Color(y)) => {
            (x.r - y.r).abs() < 1e-4 && (x.g - y.g).abs() < 1e-4 && (x.b - y.b).abs() < 1e-4
        }
        _ => a == b,
    }
}

/// The path of `e` from `root` (names, `/`-separated; `""` for `root` itself), if it's under it.
pub fn path_of(scene: &Scene, root: Entity, e: Entity) -> Option<String> {
    let mut names = Vec::new();
    let mut at = e;
    while at != root {
        names.push(scene.name(at));
        at = scene.parent(at)?;
    }
    names.reverse();
    Some(names.join("/"))
}

/// A recorded rotation (Euler degrees) made continuous with the key before it: each angle
/// moved by whole turns to be within half a turn of `prev`'s, so 170° then -170° is kept as
/// 190° and turns the short way. Other values as they are.
pub fn continuous(prev: Option<&KeyValue>, now: KeyValue) -> KeyValue {
    match (prev, now) {
        (Some(KeyValue::Vector(p)), KeyValue::Vector(v)) => {
            let near = |a: f32, b: f32| b + ((a - b) / 360.0).round() * 360.0;
            KeyValue::Vector(Vec3::new(near(p.x, v.x), near(p.y, v.y), near(p.z, v.z)))
        }
        (_, now) => now,
    }
}

/// The entity at `path` (names, `/`-separated) under `root`; `""` is `root`. A name ending
/// in `#k` that no child has is the one after k others of that name (`Box#1` the second
/// `Box`): a model's siblings may share a name.
pub fn find_path(scene: &Scene, root: Entity, path: &str) -> Option<Entity> {
    let mut at = root;
    for name in path.split('/').filter(|n| !n.is_empty()) {
        let children = scene.children(at);
        at = match children.iter().copied().find(|&c| scene.name(c) == name) {
            Some(c) => c,
            None => {
                let (base, k) = name.rsplit_once('#')?;
                let k: usize = k.parse().ok()?;
                children
                    .into_iter()
                    .filter(|&c| scene.name(c) == base)
                    .nth(k)?
            }
        };
    }
    Some(at)
}

/// Sets field `path` (`position`, `color.r`) of a component to `v`. False when it can't.
fn set_field(value: &mut dyn Reflect, path: &str, v: &KeyValue) -> bool {
    let Ok(field) = value.reflect_path_mut(path) else {
        return false;
    };
    match v {
        KeyValue::Number(n) => {
            if let Some(f) = field.try_downcast_mut::<f32>() {
                *f = *n;
                return true;
            }
        }
        KeyValue::Vector(x) => {
            if let Some(f) = field.try_downcast_mut::<Vec3>() {
                *f = *x;
                return true;
            }
            if let Some(q) = field.try_downcast_mut::<Quat>() {
                let r = *x * (std::f32::consts::PI / 180.0);
                *q = Quat::from_euler(glam::EulerRot::YXZ, r.y, r.x, r.z);
                return true;
            }
            if let Some(f) = field.try_downcast_mut::<glam::Vec2>() {
                *f = x.truncate();
                return true;
            }
        }
        KeyValue::Rotation(r) => {
            if let Some(q) = field.try_downcast_mut::<Quat>() {
                *q = *r;
                return true;
            }
        }
        KeyValue::Color(c) => {
            if let Some(f) = field.try_downcast_mut::<Color>() {
                *f = *c;
                return true;
            }
            if let Some(f) = field.try_downcast_mut::<Rgba>() {
                *f = Rgba::new(c.r, c.g, c.b, f.a);
                return true;
            }
        }
        KeyValue::Bool(b) => {
            if let Some(f) = field.try_downcast_mut::<bool>() {
                *f = *b;
                return true;
            }
        }
        KeyValue::Text(s) => {
            if let Some(f) = field.try_downcast_mut::<String>() {
                f.clone_from(s);
                return true;
            }
            // An asset reference: a struct around one string.
            if let ReflectMut::TupleStruct(ts) = field.reflect_mut()
                && let Some(inner) = ts.field_mut(0)
                && let Some(f) = inner.try_downcast_mut::<String>()
            {
                f.clone_from(s);
                return true;
            }
        }
    }
    false
}

/// Where tracks' paths lead under one root: each found once, again when the scene's
/// hierarchy changes (an entity added, removed, moved or renamed). What a player keeps from
/// frame to frame so a clip doesn't search for its entities every time.
#[derive(Clone, Debug, Default)]
pub struct Bindings {
    structure: u64,
    root: Option<Entity>,
    found: std::collections::HashMap<String, Option<Entity>>,
}

impl Bindings {
    /// The entity at `path` under `root` (see [`find_path`]). A model's clip names its paths
    /// from the model's top node (`top/arm/hand`); where the entity it plays on is that top
    /// node itself (a scene laid out by the reference engine names it after the instance),
    /// the path is found without its first name (`arm/hand`), when it isn't found whole.
    pub fn find(&mut self, scene: &Scene, root: Entity, path: &str) -> Option<Entity> {
        if self.structure != scene.structure() || self.root != Some(root) {
            self.found.clear();
            self.structure = scene.structure();
            self.root = Some(root);
        }
        if let Some(e) = self.found.get(path) {
            return *e;
        }
        let e = find_path(scene, root, path).or_else(|| {
            let (_, rest) = path.split_once('/')?;
            find_path(scene, root, rest)
        });
        self.found.insert(path.to_owned(), e);
        e
    }
}

/// Applies `clip` at `time` to `root` and its descendants. Tracks whose entity, component or
/// field isn't there are left out; returns how many applied.
pub fn apply(scene: &mut Scene, root: Entity, clip: &AnimationClip, time: f32) -> usize {
    apply_bound(scene, root, clip, time, &mut Bindings::default())
}

/// [`apply`], finding the tracks' entities through `bindings` (kept between frames).
pub fn apply_bound(
    scene: &mut Scene,
    root: Entity,
    clip: &AnimationClip,
    time: f32,
    bindings: &mut Bindings,
) -> usize {
    let mut applied = 0;
    for track in &clip.tracks {
        let Some(value) = track.sample(time) else {
            continue;
        };
        if track.property == ACTIVE {
            applied += usize::from(set_active(scene, root, &track.path, &value, bindings));
            continue;
        }
        if let Some(name) = track.property.strip_prefix(MATERIAL) {
            applied += usize::from(set_material(
                scene,
                root,
                &track.path,
                name,
                &value,
                bindings,
            ));
            continue;
        }
        applied += usize::from(set_value(
            scene,
            root,
            &track.path,
            &track.property,
            &value,
            bindings,
        ));
    }
    applied
}

/// The property a track switches its entity on and off with (as the Inspector's checkbox by
/// its name does): a checkbox, stepping from key to key. What's under it follows.
pub const ACTIVE: &str = "Entity.active";

/// Switches the entity at `path` under `root` on or off. False when it isn't there or the
/// value isn't a checkbox's.
fn set_active(
    scene: &mut Scene,
    root: Entity,
    path: &str,
    value: &KeyValue,
    bindings: &mut Bindings,
) -> bool {
    let (Some(e), KeyValue::Bool(on)) = (bindings.find(scene, root, path), value) else {
        return false;
    };
    if scene.is_active(e) != *on {
        scene.set_active(e, *on);
    }
    true
}

/// What a track's property starts with to animate a property of its mesh renderer's
/// material, for that renderer alone (`Material.opacity`, as scripts' `set_float` does): a
/// screen fading, a glow pulsing, without a material of its own for each step.
pub const MATERIAL: &str = "Material.";

/// Sets material property `name` of the mesh renderer at `path` under `root` (its own
/// [`MaterialOverrides`](crate::MaterialOverrides)). False when there's no mesh renderer there
/// or the value isn't one a material takes.
fn set_material(
    scene: &mut Scene,
    root: Entity,
    path: &str,
    name: &str,
    value: &KeyValue,
    bindings: &mut Bindings,
) -> bool {
    use crate::{MaterialOverrides, ShaderValue};
    let Some(e) = bindings.find(scene, root, path) else {
        return false;
    };
    let v = match value {
        KeyValue::Number(n) => ShaderValue::Number(*n),
        KeyValue::Bool(b) => ShaderValue::Number(if *b { 1.0 } else { 0.0 }),
        KeyValue::Color(c) => ShaderValue::Color([c.r, c.g, c.b, 1.0]),
        KeyValue::Vector(v) => ShaderValue::Vector([v.x, v.y, v.z, 0.0]),
        KeyValue::Text(g) => ShaderValue::Texture(g.clone()),
        KeyValue::Rotation(_) => return false,
    };
    if name.is_empty() || !scene.has::<crate::components::MeshRenderer>(e) {
        return false;
    }
    if !scene.has::<MaterialOverrides>(e) {
        scene.insert(e, MaterialOverrides::default());
    }
    // Through the world as it is: the hierarchy doesn't change (what's found by path stays
    // found, every animation's and skin's).
    let Ok(mut o) = scene.world().get::<&mut MaterialOverrides>(e) else {
        return false;
    };
    if o.0.get(name) != Some(&v) {
        o.0.insert(name.to_owned(), v);
    }
    true
}

/// Sets `property` (`Component.field`) of the entity at `path` under `root` to `value`.
/// False when the entity, component or field isn't there.
pub fn set_value(
    scene: &Scene,
    root: Entity,
    path: &str,
    property: &str,
    value: &KeyValue,
    bindings: &mut Bindings,
) -> bool {
    let Some(e) = bindings.find(scene, root, path) else {
        return false;
    };
    let Some((component, field)) = property.split_once('.') else {
        return false;
    };
    // Transforms, the most animated (every bone): set as they are, without reflection.
    if component == "Transform"
        && let Some(ok) = set_transform(scene, e, field, value)
    {
        return ok;
    }
    let Some(info) = registry::component(component) else {
        return false;
    };
    let mut ok = false;
    info.edit(scene.world(), e, &mut |c| {
        ok = set_field(c, field, value);
    });
    ok
}

/// A Transform's whole position, rotation or scale set directly; `None` for anything else
/// (a single axis), left to reflection.
fn set_transform(scene: &Scene, e: Entity, field: &str, v: &KeyValue) -> Option<bool> {
    use crate::components::Transform;
    let Ok(mut t) = scene.world().get::<&mut Transform>(e) else {
        return Some(false);
    };
    match (field, v) {
        ("position", KeyValue::Vector(x)) => t.position = *x,
        ("scale", KeyValue::Vector(x)) => t.scale = *x,
        ("rotation", KeyValue::Rotation(q)) => t.rotation = *q,
        ("rotation", KeyValue::Vector(x)) => {
            let r = *x * (std::f32::consts::PI / 180.0);
            t.rotation = Quat::from_euler(glam::EulerRot::YXZ, r.y, r.x, r.z);
        }
        _ => return None,
    }
    Some(true)
}

#[cfg(test)]
mod tests {

    #[test]
    fn recorded_rotations_turn_the_short_way() {
        let prev = KeyValue::Vector(Vec3::new(170.0, 0.0, 350.0));
        let now = KeyValue::Vector(Vec3::new(-170.0, 10.0, 5.0));
        assert_eq!(
            continuous(Some(&prev), now.clone()),
            KeyValue::Vector(Vec3::new(190.0, 10.0, 365.0))
        );
        assert_eq!(
            continuous(None, now.clone()),
            now,
            "nothing before: as it is"
        );
    }

    use super::*;
    use crate::components::{MeshRenderer, Transform};

    fn key(time: f32, value: KeyValue, interpolation: Interpolation) -> Keyframe {
        Keyframe {
            time,
            value,
            interpolation,
        }
    }

    #[test]
    fn tracks_interpolate_between_their_keys() {
        let track = AnimationTrack {
            path: String::new(),
            property: "Transform.position".into(),
            keys: vec![
                key(0.0, KeyValue::Vector(Vec3::ZERO), Interpolation::Linear),
                key(1.0, KeyValue::Vector(Vec3::X * 2.0), Interpolation::Smooth),
                key(2.0, KeyValue::Vector(Vec3::X * 4.0), Interpolation::Step),
                key(3.0, KeyValue::Vector(Vec3::Y), Interpolation::Linear),
            ],
        };
        assert_eq!(track.sample(-1.0), Some(KeyValue::Vector(Vec3::ZERO)));
        assert_eq!(track.sample(0.5), Some(KeyValue::Vector(Vec3::X)));
        // Smooth: slower at the ends, a quarter of the way is under a quarter.
        let Some(KeyValue::Vector(v)) = track.sample(1.25) else {
            unreachable!()
        };
        assert!(v.x > 2.0 && v.x < 2.5, "{v}");
        assert_eq!(
            track.sample(2.9),
            Some(KeyValue::Vector(Vec3::X * 4.0)),
            "step"
        );
        assert_eq!(track.sample(9.0), Some(KeyValue::Vector(Vec3::Y)), "held");
    }

    /// A long recording's track gives, anywhere in it, what its two keys around that time
    /// give: at a key, that key; two keys at one time (a cut), the later one from then.
    #[test]
    fn long_tracks_sample_the_keys_around_the_time() {
        let mut keys: Vec<Keyframe> = (0..3000)
            .map(|i| {
                let t = i as f32 / 30.0;
                key(t, KeyValue::Number((t * 7.0).sin()), Interpolation::Linear)
            })
            .collect();
        // A cut at 50 s: a second key at the same time.
        keys.insert(
            1501,
            key(50.0, KeyValue::Number(9.0), Interpolation::Linear),
        );
        let track = AnimationTrack {
            path: String::new(),
            property: "Light.intensity".into(),
            keys,
        };
        // Each key's own value at its time, and halfway to the next.
        for w in track.keys.windows(2).step_by(37) {
            let [a, b] = w else { unreachable!() };
            if a.time == b.time {
                continue;
            }
            assert_eq!(track.sample(a.time), Some(a.value.clone()), "at {}", a.time);
            let mid = (a.time + b.time) / 2.0;
            let (Some(KeyValue::Number(got)), KeyValue::Number(x), KeyValue::Number(y)) =
                (track.sample(mid), &a.value, &b.value)
            else {
                unreachable!()
            };
            assert!((got - (x + y) / 2.0).abs() < 1e-4, "at {mid}: {got}");
        }
        assert_eq!(
            track.sample(50.0),
            Some(KeyValue::Number(9.0)),
            "the cut's later key"
        );
        assert_eq!(
            track.sample(500.0),
            track.keys.last().map(|k| k.value.clone()),
            "held after the last"
        );
    }

    /// A morph target's weight is keyed by its index in Blend Shapes.
    #[test]
    fn blend_shape_weights_are_animated() {
        let mut scene = Scene::new("t");
        let face = scene.spawn("Face", None);
        scene.insert(
            face,
            crate::components::BlendShapes {
                weights: vec![0.0, 0.0],
            },
        );
        let clip = AnimationClip {
            rest: Vec::new(),
            events: Vec::new(),
            tracks: vec![AnimationTrack {
                path: String::new(),
                property: "Blend Shapes.weights[1]".into(),
                keys: vec![
                    key(0.0, KeyValue::Number(0.0), Interpolation::Linear),
                    key(1.0, KeyValue::Number(1.0), Interpolation::Linear),
                ],
            }],
        };
        assert_eq!(apply(&mut scene, face, &clip, 0.25), 1);
        let w = scene
            .get::<crate::components::BlendShapes>(face)
            .map(|b| b.weights);
        assert_eq!(w, Some(vec![0.0, 0.25]));
    }

    /// Bindings find a track's entity once, and again when the hierarchy changes.
    #[test]
    fn bindings_follow_renames() {
        let mut scene = Scene::new("t");
        let robot = scene.spawn("Robot", None);
        let arm = scene.spawn("Arm", Some(robot));
        let clip = AnimationClip {
            rest: Vec::new(),
            events: Vec::new(),
            tracks: vec![AnimationTrack {
                path: "Arm".into(),
                property: "Transform.position".into(),
                keys: vec![key(0.0, KeyValue::Vector(Vec3::X), Interpolation::Linear)],
            }],
        };
        let mut b = Bindings::default();
        assert_eq!(apply_bound(&mut scene, robot, &clip, 0.0, &mut b), 1);
        assert_eq!(scene.transform(arm).position, Vec3::X);
        scene.set_name(arm, "Leg");
        assert_eq!(
            apply_bound(&mut scene, robot, &clip, 0.0, &mut b),
            0,
            "no Arm now"
        );
        let other = scene.spawn("Arm", Some(robot));
        assert_eq!(apply_bound(&mut scene, robot, &clip, 0.0, &mut b), 1);
        assert_eq!(scene.transform(other).position, Vec3::X);
        // A single axis goes through reflection.
        let mut clip = clip;
        clip.tracks[0].property = "Transform.position.y".into();
        clip.tracks[0].keys[0].value = KeyValue::Number(5.0);
        assert_eq!(apply_bound(&mut scene, robot, &clip, 0.0, &mut b), 1);
        assert_eq!(scene.transform(other).position, Vec3::new(1.0, 5.0, 0.0));
    }

    /// A model's clip names its paths from the model's top node; played on an entity that is
    /// that node (named otherwise), they're found without the top's name. A whole path that
    /// is there comes first.
    #[test]
    fn model_clips_find_their_nodes_under_an_entity_that_is_the_top() {
        let mut scene = Scene::new("t");
        let pieces = scene.spawn("Floating Pieces", None);
        let queen = scene.spawn("locator_queen", Some(pieces));
        let clip = AnimationClip {
            rest: Vec::new(),
            events: Vec::new(),
            tracks: vec![AnimationTrack {
                path: "pieces_root/locator_queen".into(),
                property: "Transform.position".into(),
                keys: vec![key(0.0, KeyValue::Vector(Vec3::Y), Interpolation::Linear)],
            }],
        };
        let mut b = Bindings::default();
        assert_eq!(apply_bound(&mut scene, pieces, &clip, 0.0, &mut b), 1);
        assert_eq!(scene.transform(queen).position, Vec3::Y);
        // Laid out as placed models are (the top a child of the entity): the whole path.
        let top = scene.spawn("pieces_root", Some(pieces));
        let placed = scene.spawn("locator_queen", Some(top));
        scene.set_transform(queen, Transform::default());
        assert_eq!(apply_bound(&mut scene, pieces, &clip, 0.0, &mut b), 1);
        assert_eq!(scene.transform(placed).position, Vec3::Y);
        assert_eq!(
            scene.transform(queen).position,
            Vec3::ZERO,
            "not the near miss"
        );
    }

    /// A path tells siblings of one name apart by `#k` (the one after k others); a child
    /// named so itself comes first.
    #[test]
    fn paths_find_siblings_of_one_name_by_their_place() {
        let mut scene = Scene::new("t");
        let top = scene.spawn("Top", None);
        let first = scene.spawn("Box", Some(top));
        let lid = scene.spawn("Lid", Some(top));
        let second = scene.spawn("Box", Some(top));
        let pin = scene.spawn("Pin", Some(second));
        assert_eq!(find_path(&scene, top, "Box"), Some(first));
        assert_eq!(find_path(&scene, top, "Box#0"), Some(first));
        assert_eq!(find_path(&scene, top, "Box#1"), Some(second));
        assert_eq!(find_path(&scene, top, "Box#1/Pin"), Some(pin));
        assert_eq!(find_path(&scene, top, "Lid"), Some(lid));
        assert_eq!(find_path(&scene, top, "Box#2"), None);
        assert_eq!(find_path(&scene, top, "Box#x"), None);
        assert_eq!(find_path(&scene, top, "Lid#1"), None);
        let named = scene.spawn("Box#1", Some(top));
        assert_eq!(find_path(&scene, top, "Box#1"), Some(named));
    }

    /// `Entity.active` tracks switch their entity on and off, stepping (what's under it
    /// follows); other values are left out.
    #[test]
    fn tracks_switch_entities_on_and_off() {
        let mut scene = Scene::new("t");
        let set = scene.spawn("Set", None);
        let hall = scene.spawn("Hall", Some(set));
        let wall = scene.spawn("Wall", Some(hall));
        let clip = AnimationClip {
            rest: Vec::new(),
            events: Vec::new(),
            tracks: vec![AnimationTrack {
                path: "Hall".into(),
                property: ACTIVE.into(),
                keys: vec![
                    key(0.0, KeyValue::Bool(true), Interpolation::Linear),
                    key(1.0, KeyValue::Bool(false), Interpolation::Linear),
                    key(2.0, KeyValue::Bool(true), Interpolation::Linear),
                ],
            }],
        };
        let mut b = Bindings::default();
        assert_eq!(apply_bound(&mut scene, set, &clip, 0.5, &mut b), 1);
        assert!(scene.is_active(hall), "it steps: on till the next key");
        apply_bound(&mut scene, set, &clip, 1.5, &mut b);
        assert!(!scene.is_active(hall));
        assert!(!scene.active_in_hierarchy(wall), "what's under it follows");
        assert!(scene.is_active(wall), "keeping its own flag");
        apply_bound(&mut scene, set, &clip, 2.5, &mut b);
        assert!(scene.active_in_hierarchy(wall));
        // Switched off, it's still found to be switched on again.
        apply_bound(&mut scene, set, &clip, 1.5, &mut b);
        assert_eq!(apply_bound(&mut scene, set, &clip, 2.0, &mut b), 1);
        assert!(scene.is_active(hall));
        let mut clip = clip;
        clip.tracks[0].keys = vec![key(0.0, KeyValue::Number(0.0), Interpolation::Step)];
        assert_eq!(apply_bound(&mut scene, set, &clip, 0.0, &mut b), 0);
        assert!(scene.is_active(hall));
    }

    /// `Material.` tracks set their renderer's own material properties (numbers, colours,
    /// vectors, textures), as scripts do, the hierarchy left as it is; not where there's no
    /// mesh renderer.
    #[test]
    fn tracks_animate_a_renderers_material() {
        use crate::{MaterialOverrides, ShaderValue};
        let mut scene = Scene::new("t");
        let set = scene.spawn("Set", None);
        let screen = scene.spawn("Screen", Some(set));
        scene.insert(screen, MeshRenderer::default());
        let empty = scene.spawn("Empty", Some(set));
        let track = |path: &str, property: &str, keys: Vec<Keyframe>| AnimationTrack {
            path: path.into(),
            property: property.into(),
            keys,
        };
        let clip = AnimationClip {
            rest: Vec::new(),
            events: Vec::new(),
            tracks: vec![
                track(
                    "Screen",
                    "Material.opacity",
                    vec![
                        key(0.0, KeyValue::Number(1.0), Interpolation::Linear),
                        key(2.0, KeyValue::Number(0.0), Interpolation::Linear),
                    ],
                ),
                track(
                    "Screen",
                    "Material.tint",
                    vec![key(
                        0.0,
                        KeyValue::Color(Color::rgb(0.0, 1.0, 0.5)),
                        Interpolation::Step,
                    )],
                ),
                track(
                    "Empty",
                    "Material.opacity",
                    vec![key(0.0, KeyValue::Number(1.0), Interpolation::Step)],
                ),
                track(
                    "Screen",
                    "Material.",
                    vec![key(0.0, KeyValue::Number(1.0), Interpolation::Step)],
                ),
            ],
        };
        let mut b = Bindings::default();
        assert_eq!(apply_bound(&mut scene, set, &clip, 0.5, &mut b), 2);
        let get = |scene: &Scene, name: &str| {
            scene
                .get_ref::<MaterialOverrides>(screen)
                .and_then(|o| o.0.get(name).cloned())
        };
        assert_eq!(get(&scene, "opacity"), Some(ShaderValue::Number(0.75)));
        assert_eq!(
            get(&scene, "tint"),
            Some(ShaderValue::Color([0.0, 1.0, 0.5, 1.0]))
        );
        // Set again, the hierarchy unchanged: what's found by path stays found.
        let structure = scene.structure();
        apply_bound(&mut scene, set, &clip, 2.0, &mut b);
        assert_eq!(get(&scene, "opacity"), Some(ShaderValue::Number(0.0)));
        assert_eq!(scene.structure(), structure);
        assert!(
            !scene.has::<MaterialOverrides>(empty),
            "no renderer: nothing set"
        );
    }

    /// An interface colour's opacity animates as `color.a`; its colour as a colour, keeping
    /// the opacity.
    #[test]
    fn interface_colours_fade() {
        use crate::components::{Rgba, UiImage};
        let mut scene = Scene::new("t");
        let e = scene.spawn("Panel", None);
        scene.insert(e, UiImage::default());
        let clip = AnimationClip {
            rest: Vec::new(),
            events: Vec::new(),
            tracks: vec![
                AnimationTrack {
                    path: String::new(),
                    property: "UI Image.color.a".into(),
                    keys: vec![
                        key(0.0, KeyValue::Number(0.0), Interpolation::Linear),
                        key(1.0, KeyValue::Number(1.0), Interpolation::Linear),
                    ],
                },
                AnimationTrack {
                    path: String::new(),
                    property: "UI Image.color".into(),
                    keys: vec![key(
                        0.0,
                        KeyValue::Color(Color::rgb(0.0, 1.0, 0.0)),
                        Interpolation::Linear,
                    )],
                },
            ],
        };
        assert_eq!(apply(&mut scene, e, &clip, 0.5), 2);
        let c = scene.get::<UiImage>(e).map(|i| i.color);
        assert_eq!(c, Some(Rgba::new(0.0, 1.0, 0.0, 0.5)));
    }

    #[test]
    fn clips_animate_an_entity_and_its_children() {
        let mut scene = Scene::new("t");
        let robot = scene.spawn("Robot", None);
        let arm = scene.spawn("Arm", Some(robot));
        let hand = scene.spawn("Hand", Some(arm));
        scene.insert(hand, MeshRenderer::default());
        let clip = AnimationClip {
            rest: Vec::new(),
            events: Vec::new(),
            tracks: vec![
                AnimationTrack {
                    path: String::new(),
                    property: "Transform.position".into(),
                    keys: vec![
                        key(0.0, KeyValue::Vector(Vec3::ZERO), Interpolation::Linear),
                        key(
                            2.0,
                            KeyValue::Vector(Vec3::new(0.0, 4.0, 0.0)),
                            Interpolation::Linear,
                        ),
                    ],
                },
                AnimationTrack {
                    path: "Arm".into(),
                    property: "Transform.rotation".into(),
                    keys: vec![
                        key(0.0, KeyValue::Vector(Vec3::ZERO), Interpolation::Linear),
                        key(
                            2.0,
                            KeyValue::Vector(Vec3::new(0.0, 90.0, 0.0)),
                            Interpolation::Linear,
                        ),
                    ],
                },
                // A sprite: the hand's texture, frame by frame.
                AnimationTrack {
                    path: "Arm/Hand".into(),
                    property: "Mesh Renderer.texture".into(),
                    keys: vec![
                        key(0.0, KeyValue::Text("frame0".into()), Interpolation::Step),
                        key(1.0, KeyValue::Text("frame1".into()), Interpolation::Step),
                    ],
                },
                AnimationTrack {
                    path: "Nobody".into(),
                    property: "Transform.position".into(),
                    keys: vec![key(0.0, KeyValue::Number(1.0), Interpolation::Linear)],
                },
            ],
        };
        assert_eq!(clip.length(), 2.0);
        assert_eq!(
            apply(&mut scene, robot, &clip, 1.0),
            3,
            "the missing one is left out"
        );
        assert_eq!(scene.transform(robot).position, Vec3::new(0.0, 2.0, 0.0));
        let (yaw, _, _) = scene.transform(arm).rotation.to_euler(glam::EulerRot::YXZ);
        assert!((yaw.to_degrees() - 45.0).abs() < 1e-3);
        let tex = scene.get::<MeshRenderer>(hand).map(|m| m.texture.0);
        assert_eq!(tex.as_deref(), Some("frame1"));
        // Read back as keys hold them, and keyed where they are.
        let arm_rot = AnimationTrack {
            path: "Arm".into(),
            property: "Transform.rotation".into(),
            keys: Vec::new(),
        };
        let Some(KeyValue::Vector(r)) = read(&scene, robot, &arm_rot) else {
            unreachable!()
        };
        assert!((r.y - 45.0).abs() < 1e-3, "{r}");
        assert_eq!(path_of(&scene, robot, hand).as_deref(), Some("Arm/Hand"));
        assert_eq!(path_of(&scene, arm, robot), None);
        let mut t = clip.tracks[0].clone();
        assert_eq!(t.set_key(1.0, KeyValue::Vector(Vec3::ONE)), 1);
        assert_eq!(t.keys.len(), 3);
        assert_eq!(t.set_key(2.0, KeyValue::Vector(Vec3::Y)), 2, "replaced");
        assert_eq!(t.keys.len(), 3);
        // Read back from its file.
        assert_eq!(AnimationClip::from_ron(&clip.to_ron()), Ok(clip));
        let _ = Transform::default();
    }
}
