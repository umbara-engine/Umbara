//! What moves characters beyond their clips: **root motion** (the walk a clip makes moving
//! the entity, not just its bones), **two-bone IK** (a foot or a hand reaching a target, the
//! knee or elbow bending to fit), **look-at** (a head turning to something) and
//! **retargeting** (a clip made for another skeleton: bones matched by name, rest poses
//! compensated).

use std::collections::HashMap;

use bevy_reflect::Reflect;
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::animation::{Bindings, KeyValue, find_path};
use crate::components::{CharacterController, EntityId, Transform};
use crate::{Entity, Scene};

/// A bone (`bone`, a path under this entity: a foot, a hand) reaching `target`, its parent
/// (knee, elbow) and grandparent (hip, shoulder) turning to fit; the joint bends towards
/// `hint` when set.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct TwoBoneIk {
    pub enabled: bool,
    /// The end bone, by its path under this entity (`Armature/Hips/UpperLeg.L/LowerLeg.L/Foot.L`).
    pub bone: String,
    pub target: EntityId,
    /// Where the middle joint points (a knee's front, an elbow's back); none: as it bends.
    pub hint: EntityId,
    /// 0: as animated, 1: reaching the target.
    pub weight: f32,
    /// The end bone turned as the target is (a hand on a handle).
    pub match_rotation: bool,
}

impl Default for TwoBoneIk {
    fn default() -> Self {
        TwoBoneIk {
            enabled: true,
            bone: String::new(),
            target: EntityId::default(),
            hint: EntityId::default(),
            weight: 1.0,
            match_rotation: false,
        }
    }
}

/// Which of a bone's own axes is its front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum BoneAxis {
    #[default]
    PosZ,
    NegZ,
    PosY,
    NegY,
    PosX,
    NegX,
}

impl BoneAxis {
    pub fn vector(self) -> Vec3 {
        match self {
            BoneAxis::PosZ => Vec3::Z,
            BoneAxis::NegZ => Vec3::NEG_Z,
            BoneAxis::PosY => Vec3::Y,
            BoneAxis::NegY => Vec3::NEG_Y,
            BoneAxis::PosX => Vec3::X,
            BoneAxis::NegX => Vec3::NEG_X,
        }
    }
}

/// A bone (`bone`, a path under this entity: the head, the neck) turned towards `target`, no
/// more than `max_angle` degrees from how it's animated.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct LookAt {
    pub enabled: bool,
    pub bone: String,
    pub target: EntityId,
    /// The bone's axis that points where it looks.
    pub forward: BoneAxis,
    pub max_angle: f32,
    /// 0: as animated, 1: looking at the target (within the angle).
    pub weight: f32,
}

impl Default for LookAt {
    fn default() -> Self {
        LookAt {
            enabled: true,
            bone: String::new(),
            target: EntityId::default(),
            forward: BoneAxis::PosZ,
            max_angle: 70.0,
            weight: 1.0,
        }
    }
}

/// Root motion as it runs (per animated entity, not saved): which bone carries it, where it
/// was last frame and where it's kept (in the entity's space).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RootMotionState {
    bone: Option<String>,
    prev: Option<Vec3>,
    anchor: Option<Vec3>,
    /// The bone's movement this frame as its clip has it (its parent's space), when the
    /// player knows it: taken instead of the difference from last frame.
    given: Option<Vec3>,
}

impl RootMotionState {
    /// The clip went back to its start: no motion from where it was to there.
    pub fn restart(&mut self) {
        self.prev = None;
    }

    /// The bone's movement this frame, as the clip has it (in its parent's space): what
    /// the next [`root_motion`] moves the entity by.
    pub fn give(&mut self, local: Vec3) {
        self.given = Some(local);
    }

    /// The bone carrying root motion in poses like `pose`: `bone` (a path), or when empty the
    /// hips, or the shallowest bone whose position is animated. Picked once.
    pub fn bone(&mut self, pose: &[(String, String, KeyValue)], bone: &str) -> Option<&str> {
        let positions = |p: &&(String, String, KeyValue)| {
            p.1 == "Transform.position" && !p.0.is_empty() && matches!(p.2, KeyValue::Vector(_))
        };
        if self.bone.is_none() {
            self.bone = if bone.is_empty() {
                pose.iter()
                    .filter(positions)
                    .find(|p| humanoid(last(&p.0)) == "hips")
                    .or_else(|| {
                        pose.iter()
                            .filter(positions)
                            .min_by_key(|p| p.0.matches('/').count())
                    })
                    .map(|p| p.0.clone())
            } else {
                Some(bone.to_owned())
            };
        }
        self.bone.as_deref()
    }
}

/// Root motion a Character Controller hasn't taken yet (world meters): the runtime moves the
/// character by it (sliding along walls, up steps) and clears it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RootMotionDelta(pub Vec3);

/// The part of a pose's root bone motion that moves the entity: of `pose` (applied to
/// `root`), the bone `bone` (a path; empty: the hips, or the shallowest bone with positions),
/// its movement along the ground since the last frame, in the world. The pose keeps the bone
/// over where it started (its height as animated), so it walks in place.
pub fn root_motion(
    scene: &Scene,
    root: Entity,
    pose: &mut [(String, String, KeyValue)],
    bone: &str,
    state: &mut RootMotionState,
    bindings: &mut Bindings,
) -> Vec3 {
    let Some(path) = state.bone(pose, bone).map(str::to_owned) else {
        return Vec3::ZERO;
    };
    let given = state.given.take();
    let Some(entry) = pose
        .iter_mut()
        .find(|p| p.0 == path && p.1 == "Transform.position")
    else {
        return Vec3::ZERO;
    };
    let KeyValue::Vector(local) = entry.2 else {
        return Vec3::ZERO;
    };
    let Some(b) = bindings.find(scene, root, &path) else {
        return Vec3::ZERO;
    };
    let parent = scene
        .parent(b)
        .map_or(Mat4::IDENTITY, |p| scene.global_matrix(p));
    let entity = scene.global_matrix(root);
    // In the entity's space: its up is the ground's.
    let to_entity = entity.inverse() * parent;
    let at = to_entity.transform_point3(local);
    let mut moved = Vec3::ZERO;
    if let Some(g) = given {
        let d = to_entity.transform_vector3(g);
        moved = Vec3::new(d.x, 0.0, d.z);
    } else if let Some(prev) = state.prev {
        let d = Vec3::new(at.x - prev.x, 0.0, at.z - prev.z);
        // The clip went round (or jumped): no motion this frame.
        if d.length() < 1.0 {
            moved = d;
        }
    }
    state.prev = Some(at);
    // Kept where the clip started it (this frame's walk back from where it is).
    let anchor = *state
        .anchor
        .get_or_insert(Vec3::new(at.x - moved.x, 0.0, at.z - moved.z));
    let kept = Vec3::new(anchor.x, at.y, anchor.z);
    entry.2 = KeyValue::Vector(to_entity.inverse().transform_point3(kept));
    let world = entity.transform_vector3(moved);
    Vec3::new(world.x, 0.0, world.z)
}

/// Moves `e` by root motion `world` (meters): its transform, or (with a Character Controller)
/// left for the runtime to move the character by.
pub fn apply_root_motion(scene: &mut Scene, e: Entity, world: Vec3) {
    if world == Vec3::ZERO {
        return;
    }
    if scene.get_ref::<CharacterController>(e).is_some() {
        let before = scene.get::<RootMotionDelta>(e).map_or(Vec3::ZERO, |d| d.0);
        scene.insert(e, RootMotionDelta(before + world));
        return;
    }
    let local = match scene.parent(e) {
        Some(p) => scene.global_matrix(p).inverse().transform_vector3(world),
        None => world,
    };
    let mut t = scene.transform(e);
    t.position += local;
    scene.set_transform(e, t);
}

/// A bone's world rotation (from its world matrix).
fn world_rotation(scene: &Scene, e: Entity) -> Quat {
    scene.global_matrix(e).to_scale_rotation_translation().1
}

/// Sets `e`'s rotation so it's `world` in the world, `weight` of the way from what it is.
fn set_world_rotation(scene: &mut Scene, e: Entity, world: Quat, weight: f32) {
    let parent = scene
        .parent(e)
        .map_or(Quat::IDENTITY, |p| world_rotation(scene, p));
    let mut t: Transform = scene.transform(e);
    let wanted = (parent.inverse() * world).normalize();
    t.rotation = t.rotation.slerp(wanted, weight.clamp(0.0, 1.0));
    scene.set_transform(e, t);
}

/// Solves every enabled Two Bone IK and Look At, after the animations (IK first: a head looks
/// from where the body ended up).
pub fn solve(scene: &mut Scene) {
    let world = scene.world();
    if world.query::<&TwoBoneIk>().iter().next().is_none()
        && world.query::<&LookAt>().iter().next().is_none()
    {
        return;
    }
    let iks: Vec<(Entity, TwoBoneIk)> = scene
        .active_with::<TwoBoneIk>()
        .into_iter()
        .filter_map(|e| Some((e, scene.get::<TwoBoneIk>(e)?)))
        .filter(|(_, k)| k.enabled && k.weight > 0.0)
        .collect();
    for (e, k) in iks {
        two_bone(scene, e, &k);
    }
    let looks: Vec<(Entity, LookAt)> = scene
        .active_with::<LookAt>()
        .into_iter()
        .filter_map(|e| Some((e, scene.get::<LookAt>(e)?)))
        .filter(|(_, l)| l.enabled && l.weight > 0.0)
        .collect();
    for (e, l) in looks {
        look_at(scene, e, &l);
    }
}

fn two_bone(scene: &mut Scene, root: Entity, k: &TwoBoneIk) {
    let Some(target) = scene.entity(k.target) else {
        return;
    };
    let Some(c) = find_path(scene, root, &k.bone) else {
        return;
    };
    let (Some(b), Some(a)) = (
        scene.parent(c),
        scene.parent(c).and_then(|b| scene.parent(b)),
    ) else {
        return;
    };
    let pos = |e: Entity| scene.global_matrix(e).w_axis.truncate();
    let (pa, pb, pc, t) = (pos(a), pos(b), pos(c), pos(target));
    let (l1, l2) = (pb.distance(pa), pc.distance(pb));
    if l1 < 1e-5 || l2 < 1e-5 {
        return;
    }
    // Bones too short to bend between the bounds, or a bone somewhere not finite: left as
    // they are (clamp panics on either).
    let (lo, hi) = ((l1 - l2).abs() + 1e-4, l1 + l2 - 1e-4);
    if lo.is_nan() || hi.is_nan() || lo > hi {
        return;
    }
    let d = t.distance(pa).clamp(lo, hi);
    // The bend at the middle joint: as wide as reaching `d` needs.
    let (ba, bc) = (pa - pb, pc - pb);
    let current = ba.angle_between(bc);
    let wanted = ((l1 * l1 + l2 * l2 - d * d) / (2.0 * l1 * l2))
        .clamp(-1.0, 1.0)
        .acos();
    let mut axis = ba.cross(bc);
    if axis.length_squared() < 1e-10 {
        // Straight: bend towards the hint, or any way.
        let towards = scene.entity(k.hint).map_or(Vec3::Y, |h| pos(h) - pb);
        axis = ba.cross(towards).normalize_or(ba.any_orthonormal_vector());
    }
    let bend = Quat::from_axis_angle(axis.normalize(), wanted - current);
    let pc_bent = pb + bend * bc;
    // The upper bone aims the end at the target.
    let aim = Quat::from_rotation_arc(
        (pc_bent - pa).normalize_or(Vec3::Y),
        (t - pa).normalize_or(Vec3::Y),
    );
    // Then turned about that line so the middle joint points at the hint.
    let mut twist = Quat::IDENTITY;
    if let Some(h) = scene.entity(k.hint) {
        let line = (t - pa).normalize_or(Vec3::Y);
        let flat = |v: Vec3| (v - line * v.dot(line)).normalize_or_zero();
        let (from, to) = (flat(aim * (pb - pa)), flat(pos(h) - pa));
        if from != Vec3::ZERO && to != Vec3::ZERO {
            twist = Quat::from_rotation_arc(from, to);
        }
    }
    let turn = twist * aim;
    let (ra, rb) = (world_rotation(scene, a), world_rotation(scene, b));
    set_world_rotation(scene, a, turn * ra, k.weight);
    set_world_rotation(scene, b, turn * bend * rb, k.weight);
    if k.match_rotation {
        let rt = world_rotation(scene, target);
        set_world_rotation(scene, c, rt, k.weight);
    }
}

fn look_at(scene: &mut Scene, root: Entity, l: &LookAt) {
    let (Some(target), Some(bone)) = (scene.entity(l.target), find_path(scene, root, &l.bone))
    else {
        return;
    };
    let m = scene.global_matrix(bone);
    let at = m.w_axis.truncate();
    let rot = world_rotation(scene, bone);
    let front = rot * l.forward.vector();
    let want = (scene.global_matrix(target).w_axis.truncate() - at).normalize_or(front);
    let (axis, angle) = Quat::from_rotation_arc(front, want).to_axis_angle();
    let angle = angle.min(l.max_angle.max(0.0).to_radians());
    set_world_rotation(
        scene,
        bone,
        Quat::from_axis_angle(axis, angle) * rot,
        l.weight,
    );
}

// ---- Retargeting ----

/// A bone's name without what tells skeletons apart: lower case, without a rig's prefix
/// (`mixamorig:`), without spaces, dots and underscores.
fn plain(name: &str) -> String {
    let n = name.rsplit(':').next().unwrap_or(name);
    n.chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase()
}

fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A bone's part of a human body (`l_upperarm`, `hips`), whatever the skeleton calls it
/// (`LeftArm`, `UpperArm.L`, `mixamorig:LeftArm`, `upperarm_l`…); the plain name when it isn't
/// one it knows (fingers, tails, props).
pub fn humanoid(name: &str) -> String {
    let raw = name.rsplit(':').next().unwrap_or(name).to_ascii_lowercase();
    // The side: a word (left, right) or a letter apart from the rest (`.l`, `_r`, `l_`).
    let mut side = "";
    let mut core = raw.clone();
    if core.contains("left") {
        side = "l_";
        core = core.replace("left", "");
    } else if core.contains("right") {
        side = "r_";
        core = core.replace("right", "");
    } else {
        for (s, tag) in [("l", "l_"), ("r", "r_")] {
            let ends = [".", "_", " ", "-"]
                .iter()
                .any(|sep| core.ends_with(&format!("{sep}{s}")));
            let starts = [".", "_", " ", "-"]
                .iter()
                .any(|sep| core.starts_with(&format!("{s}{sep}")));
            if ends {
                side = tag;
                core.truncate(core.len() - 2);
                break;
            }
            if starts {
                side = tag;
                core = core[2..].to_owned();
                break;
            }
        }
    }
    let core: String = core.chars().filter(char::is_ascii_alphanumeric).collect();
    let fingers = ["thumb", "index", "middle", "ring", "pinky", "little"];
    if core.ends_with("end") || fingers.iter().any(|f| core.contains(f)) {
        return format!("{side}{core}");
    }
    let part = if core.contains("hip") || core.contains("pelvis") {
        "hips"
    } else if core.contains("neck") {
        "neck"
    } else if core.contains("head") {
        "head"
    } else if core.contains("shoulder") || core.contains("clavicle") {
        "shoulder"
    } else if core.contains("forearm") || core.contains("lowerarm") || core.contains("elbow") {
        "lowerarm"
    } else if core.contains("arm") {
        "upperarm"
    } else if core.contains("hand") || core.contains("wrist") {
        "hand"
    } else if core.contains("upleg") || core.contains("upperleg") || core.contains("thigh") {
        "upperleg"
    } else if core.contains("toe") {
        "toes"
    } else if core.contains("foot") || core.contains("ankle") {
        "foot"
    } else if core.contains("leg")
        || core.contains("calf")
        || core.contains("shin")
        || core.contains("knee")
    {
        "lowerleg"
    } else {
        return format!("{side}{core}");
    };
    format!("{side}{part}")
}

/// A skeleton's bones by their body part (and plain name), with their rest pose: what a
/// retargeted clip lands on. Made the first time (from the entities as they stand then).
#[derive(Clone, Debug, Default)]
pub struct RetargetMap {
    structure: u64,
    /// Body part (or plain name) → the bone's path under the animated entity.
    by_part: HashMap<String, String>,
    /// Path → rest position and rotation.
    rest: HashMap<String, (Vec3, Quat)>,
}

impl RetargetMap {
    fn build(&mut self, scene: &Scene, root: Entity) {
        if self.structure == scene.structure() && !self.by_part.is_empty() {
            return;
        }
        self.structure = scene.structure();
        let first = self.rest.is_empty();
        self.by_part.clear();
        let mut stack: Vec<(Entity, String)> = scene
            .children(root)
            .into_iter()
            .map(|c| (c, scene.name(c)))
            .collect();
        while let Some((e, path)) = stack.pop() {
            let name = scene.name(e);
            self.by_part
                .entry(humanoid(&name))
                .or_insert_with(|| path.clone());
            self.by_part
                .entry(plain(&name))
                .or_insert_with(|| path.clone());
            if first {
                let t = scene.transform(e);
                self.rest.insert(path.clone(), (t.position, t.rotation));
            }
            for c in scene.children(e) {
                stack.push((c, format!("{path}/{}", scene.name(c))));
            }
        }
    }
}

/// A pose made for another skeleton (`source_rest`: its bones' rest poses, by path), turned
/// into one for `root`'s: each track to the bone of the same body part (or name), rotations as
/// turned from the source's rest applied from this one's, the hips' movement scaled by the
/// skeletons' heights; other movement and scale left out (bones differ in length).
pub fn retarget_pose(
    scene: &Scene,
    root: Entity,
    pose: &mut Vec<(String, String, KeyValue)>,
    source_rest: &HashMap<String, (Vec3, Quat)>,
    map: &mut RetargetMap,
) {
    map.build(scene, root);
    let mut out = Vec::with_capacity(pose.len());
    for (path, property, value) in pose.drain(..) {
        let name = last(&path);
        let Some(target) = map
            .by_part
            .get(&humanoid(name))
            .or_else(|| map.by_part.get(&plain(name)))
            .cloned()
        else {
            continue;
        };
        let Some(&(dst_pos, dst_rot)) = map.rest.get(&target) else {
            continue;
        };
        // A clip without its skeleton's rest pose (made by hand): its values as they are.
        let src = source_rest.get(&path).copied();
        let v = match (property.as_str(), &value) {
            ("Transform.rotation", KeyValue::Rotation(q)) => match src {
                Some((_, src_rot)) => {
                    KeyValue::Rotation((dst_rot * (src_rot.inverse() * *q)).normalize())
                }
                None => value,
            },
            ("Transform.position", KeyValue::Vector(p)) if humanoid(name) == "hips" => match src {
                Some((src_pos, _)) => {
                    let ratio = dst_pos.length() / src_pos.length().max(1e-4);
                    KeyValue::Vector(dst_pos + (*p - src_pos) * ratio)
                }
                None => value,
            },
            _ => continue,
        };
        out.push((target, property, v));
    }
    *pose = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bones_are_matched_by_body_part() {
        for (a, b) in [
            ("mixamorig:LeftArm", "UpperArm.L"),
            ("mixamorig:LeftForeArm", "LowerArm.L"),
            ("mixamorig:RightUpLeg", "UpperLeg.R"),
            ("mixamorig:RightLeg", "lowerleg_r"),
            ("mixamorig:Hips", "pelvis"),
            ("LeftHand", "Hand.L"),
            ("mixamorig:LeftToeBase", "Toes.L"),
        ] {
            assert_eq!(humanoid(a), humanoid(b), "{a} / {b}");
        }
        assert_ne!(humanoid("LeftHand"), humanoid("RightHand"));
        assert_ne!(humanoid("LeftHandIndex1"), humanoid("LeftHand"));
    }

    /// A chain hip → knee → foot along +Y, 1 m each, under a character.
    fn leg() -> (Scene, Entity, Entity, Entity) {
        let mut scene = Scene::new("t");
        let root = scene.spawn("Character", None);
        let hip = scene.spawn("Hip", Some(root));
        scene.set_transform(hip, Transform::from_position(Vec3::new(0.0, 2.0, 0.0)));
        let knee = scene.spawn("Knee", Some(hip));
        scene.set_transform(knee, Transform::from_position(Vec3::new(0.0, -1.0, 0.0)));
        let foot = scene.spawn("Foot", Some(knee));
        scene.set_transform(foot, Transform::from_position(Vec3::new(0.0, -1.0, 0.0)));
        (scene, root, hip, foot)
    }

    #[test]
    fn two_bone_ik_reaches_its_target_and_bends_towards_its_hint() {
        let (mut scene, root, _, foot) = leg();
        let target = scene.spawn("Target", None);
        scene.set_transform(target, Transform::from_position(Vec3::new(0.5, 0.6, 0.0)));
        let hint = scene.spawn("Hint", None);
        scene.set_transform(hint, Transform::from_position(Vec3::new(0.0, 1.0, 2.0)));
        let (t, h) = (scene.id(target), scene.id(hint));
        scene.insert(
            root,
            TwoBoneIk {
                bone: "Hip/Knee/Foot".into(),
                target: t,
                hint: h,
                ..Default::default()
            },
        );
        solve(&mut scene);
        let at = |s: &Scene, e: Entity| s.global_matrix(e).w_axis.truncate();
        assert!(
            at(&scene, foot).distance(Vec3::new(0.5, 0.6, 0.0)) < 1e-3,
            "{}",
            at(&scene, foot)
        );
        let Some(knee) = scene.find("Knee") else {
            unreachable!()
        };
        assert!(
            at(&scene, knee).z > 0.1,
            "the knee bends towards the hint: {}",
            at(&scene, knee)
        );
        // Out of reach: as far as it goes, straight towards it.
        scene.set_transform(target, Transform::from_position(Vec3::new(0.0, 2.0, -5.0)));
        solve(&mut scene);
        assert!((at(&scene, foot).distance(Vec3::new(0.0, 2.0, 0.0)) - 2.0).abs() < 1e-2);
        // Scaled down to bones too short to bend (its bounds crossed), or a bone nowhere
        // (NaN): left as it is, no panic.
        scene.set_transform(
            root,
            Transform {
                scale: Vec3::splat(4e-5),
                ..Transform::default()
            },
        );
        solve(&mut scene);
        scene.set_transform(root, Transform::from_position(Vec3::NAN));
        solve(&mut scene);
    }

    #[test]
    fn look_at_turns_within_its_limit() {
        let mut scene = Scene::new("t");
        let root = scene.spawn("Character", None);
        let head = scene.spawn("Head", Some(root));
        let target = scene.spawn("Target", None);
        scene.set_transform(target, Transform::from_position(Vec3::new(5.0, 0.0, 0.0)));
        let id = scene.id(target);
        scene.insert(
            root,
            LookAt {
                bone: "Head".into(),
                target: id,
                max_angle: 30.0,
                ..Default::default()
            },
        );
        solve(&mut scene);
        let front = scene.transform(head).rotation * Vec3::Z;
        assert!(
            (front.angle_between(Vec3::Z).to_degrees() - 30.0).abs() < 0.1,
            "{front}"
        );
        assert!(front.x > 0.0, "towards the target");
    }

    #[test]
    fn root_motion_moves_the_entity_and_keeps_the_bone_in_place() {
        let (mut scene, root, _, _) = leg();
        let mut state = RootMotionState::default();
        let mut bindings = Bindings::default();
        let mut moved = Vec3::ZERO;
        for i in 0..5 {
            let mut pose = vec![(
                "Hip".to_owned(),
                "Transform.position".to_owned(),
                KeyValue::Vector(Vec3::new(0.0, 2.0, i as f32 * 0.1)),
            )];
            let d = root_motion(&scene, root, &mut pose, "", &mut state, &mut bindings);
            moved += d;
            apply_root_motion(&mut scene, root, d);
            assert_eq!(
                pose[0].2,
                KeyValue::Vector(Vec3::new(0.0, 2.0, 0.0)),
                "pinned"
            );
        }
        assert!(
            (moved - Vec3::new(0.0, 0.0, 0.4)).length() < 1e-4,
            "{moved}"
        );
        assert!((scene.transform(root).position.z - 0.4).abs() < 1e-4);
        // With a character controller, left for the runtime.
        scene.insert(root, CharacterController::default());
        apply_root_motion(&mut scene, root, Vec3::X);
        assert_eq!(
            scene.get::<RootMotionDelta>(root),
            Some(RootMotionDelta(Vec3::X))
        );
    }

    #[test]
    fn retargeted_poses_land_on_the_bones_of_the_same_part() {
        let (scene, root, _, _) = leg();
        // A source skeleton calling its hip "mixamorig:Hips" (resting turned a quarter).
        let rest_turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let source: HashMap<String, (Vec3, Quat)> = [(
            "Armature/mixamorig:Hips".to_owned(),
            (Vec3::new(0.0, 1.0, 0.0), rest_turn),
        )]
        .into_iter()
        .collect();
        let bend = Quat::from_rotation_x(0.3);
        let mut pose = vec![
            (
                "Armature/mixamorig:Hips".to_owned(),
                "Transform.rotation".to_owned(),
                KeyValue::Rotation(rest_turn * bend),
            ),
            (
                "Armature/mixamorig:Hips".to_owned(),
                "Transform.position".to_owned(),
                KeyValue::Vector(Vec3::new(0.0, 1.0, 0.5)),
            ),
        ];
        let mut map = RetargetMap::default();
        // The target's hip is called "Hip": the same part.
        retarget_pose(&scene, root, &mut pose, &source, &mut map);
        assert_eq!(pose.len(), 2);
        assert_eq!(pose[0].0, "Hip");
        let KeyValue::Rotation(q) = pose[0].2 else {
            unreachable!()
        };
        assert!(q.abs_diff_eq(bend, 1e-5), "the turn from its rest: {q}");
        // Moved by half a meter on a skeleton half as tall: twice as far on this one.
        assert_eq!(pose[1].2, KeyValue::Vector(Vec3::new(0.0, 2.0, 1.0)));
    }
}
