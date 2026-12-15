//! Physics for Umbara's scenes, on Rapier: the scene's rigid bodies, colliders, character
//! controllers and joints mirrored into a physics world, stepped at a fixed rate, their
//! motion written back (smoothed between steps), what touches what reported, and the
//! queries scripts make (rays, shapes, overlaps).
//!
//! The scene stays the truth: [`Physics::sync`] brings the world in line with it before each
//! step (new and removed components, changed values, entities something else moved), and
//! [`Physics::step`] writes back what physics moved.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use web_time::Instant;

use glam::{Mat4, Quat, Vec3};
use rapier3d::control::{CharacterAutostep, CharacterLength, KinematicCharacterController};
use rapier3d::math::{Pose as RPose, Rotation as RRot, Vector as RVec};
use rapier3d::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::pipeline::{ContactModificationContext, PairFilterContext, PhysicsHooks};
use rapier3d::prelude::{
    ActiveCollisionTypes, ActiveEvents, ActiveHooks, CoefficientCombineRule, ColliderBuilder,
    ColliderHandle, ColliderSet, CollisionEvent, ContactPair, EventHandler, FixedJointBuilder,
    GenericJoint, Group, ImpulseJointHandle, InteractionGroups, InteractionTestMode, JointAxis,
    LockedAxes, MassProperties, PrismaticJointBuilder, QueryFilter, Ray, RevoluteJointBuilder,
    RigidBodyBuilder, RigidBodyHandle, RigidBodySet, RigidBodyType, SharedShape, SolverFlags,
    SphericalJointBuilder, SpringJointBuilder,
};
pub use umbara_assets::MeshData;
pub use vehicles::WheelState;

pub mod cloth;
mod optimized;
mod vehicles;
use umbara_scene::components::{
    BodyType, CharacterController, Collider, ColliderShape, CombineMode, EntityId, Joint,
    JointKind, JointMotor, MeshRenderer, PhysicsMaterial, RigidBody, Transform,
};
use umbara_scene::deform::{Cloth, ClothPins, ClothPose};
use umbara_scene::settings::PhysicsSettings;
use umbara_scene::{Entity, Scene};

fn rv(v: Vec3) -> RVec {
    RVec::new(v.x, v.y, v.z)
}

fn gv(v: RVec) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}

fn rq(q: Quat) -> RRot {
    RRot::from_xyzw(q.x, q.y, q.z, q.w)
}

fn gq(q: RRot) -> Quat {
    Quat::from_xyzw(q.x, q.y, q.z, q.w)
}

fn pose(p: Vec3, q: Quat) -> RPose {
    RPose::from_parts(rv(p), rq(q))
}

/// A body's rotational inertia in the world times `w`: the torque that turns it by `w`
/// (an angular acceleration or velocity change), whatever its mass and shape.
fn inertia_times(rb: &rapier3d::prelude::RigidBody, w: Vec3) -> Vec3 {
    let mprops = &rb.mass_properties().local_mprops;
    // Its principal axes in the world.
    let axes = gq(*rb.rotation()) * gq(mprops.principal_inertia_local_frame);
    axes * (gv(mprops.principal_inertia()) * (axes.inverse() * w))
}

/// What's known of an entity from it and what's above it: whether it's active in the
/// hierarchy, and the nearest entity at or above it with a rigid body.
#[derive(Clone, Copy)]
struct Above {
    active: bool,
    rigid: Option<Entity>,
}

/// [`Above`] for `e`, remembered in `memo` for it and what's above it (the colliders under
/// one parent, a track's tiles, climb no further than it).
fn above_of(
    scene: &Scene,
    want: &umbara_scene::EntityMap<BodyKind>,
    memo: &mut umbara_scene::EntityMap<Above>,
    e: Entity,
) -> Above {
    if let Some(a) = memo.get(&e) {
        return *a;
    }
    let up = match scene.parent(e) {
        Some(p) => above_of(scene, want, memo, p),
        None => Above {
            active: true,
            rigid: None,
        },
    };
    let a = Above {
        active: up.active && scene.is_active(e),
        rigid: if matches!(want.get(&e), Some(BodyKind::Rigid(_))) {
            Some(e)
        } else {
            up.rigid
        },
    };
    memo.insert(e, a);
    a
}

/// Entities' global matrices, each worked out from its parent's (remembered in `known`):
/// what siblings share is multiplied once.
struct Matrices<'a> {
    scene: &'a Scene,
    known: &'a mut umbara_scene::EntityMap<Mat4>,
}

impl Matrices<'_> {
    fn of(&mut self, e: Entity) -> Mat4 {
        if let Some(m) = self.known.get(&e) {
            return *m;
        }
        let local = self.scene.transform(e).matrix();
        let m = match self.scene.parent(e) {
            Some(p) => self.of(p) * local,
            None => local,
        };
        self.known.insert(e, m);
        m
    }
}

/// What [`Physics::sync`] works with, kept from step to step (emptied, its room kept).
#[derive(Default)]
struct SyncScratch {
    /// The bodies the scene wants.
    want: umbara_scene::EntityMap<BodyKind>,
    /// What's above each entity asked about.
    above: umbara_scene::EntityMap<Above>,
    /// The enabled colliders, with their nearest rigid body.
    found: Vec<(Entity, Collider, Option<Entity>)>,
    /// The colliders and the body each goes on.
    colliders: Vec<(Entity, Collider, Entity)>,
    keep: umbara_scene::EntitySet,
    per_body: umbara_scene::EntityMap<usize>,
    /// Global matrices, and positions, rotations and scales.
    known: umbara_scene::EntityMap<Mat4>,
    globals: umbara_scene::EntityMap<(Vec3, Quat, Vec3)>,
}

impl SyncScratch {
    fn clear(&mut self) {
        self.want.clear();
        self.above.clear();
        self.found.clear();
        self.colliders.clear();
        self.keep.clear();
        self.per_body.clear();
        self.known.clear();
        self.globals.clear();
    }
}

/// An entity's global position, rotation and scale.
fn global(scene: &Scene, e: Entity) -> (Vec3, Quat, Vec3) {
    placed_at(scene, e, scene.global_matrix(e))
}

/// The position, rotation and scale in `m`, `e`'s global matrix.
fn placed_at(scene: &Scene, e: Entity, m: Mat4) -> (Vec3, Quat, Vec3) {
    let (s, r, t) = m.to_scale_rotation_translation();
    if r.is_finite() {
        return (t, r.normalize(), s);
    }
    // A scale of zero (its own or above it) leaves no turn in the matrix to read: the turns
    // of it and its parents, one after another, instead.
    let r = scene
        .ancestors_and_self(e)
        .fold(Quat::IDENTITY, |turn, a| scene.transform(a).rotation * turn);
    let r = if r.is_finite() && r.length_squared() > 1e-12 {
        r.normalize()
    } else {
        Quat::IDENTITY
    };
    (t, r, Vec3::new(fin(s.x), fin(s.y), fin(s.z)))
}

/// A number, or 0 where it isn't one.
fn fin(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

/// A scale with each axis at least a little way from zero, its sign kept (a mirrored
/// collider stays mirrored).
fn signed_scale(s: Vec3) -> Vec3 {
    let away = |x: f32| {
        if x < 0.0 { x.min(-1e-4) } else { x.max(1e-4) }
    };
    Vec3::new(away(s.x), away(s.y), away(s.z))
}

/// How far to move `shape` at `at` to be out of every collider it's inside of, `gap` clear of
/// them (a few passes, so that leaving one doesn't leave it in another; at most half a meter).
fn depenetrate(
    queries: &rapier3d::pipeline::QueryPipeline<'_>,
    shape: &dyn rapier3d::parry::shape::Shape,
    at: RPose,
    gap: f32,
) -> Vec3 {
    const MOST: f32 = 0.5;
    let mut total = Vec3::ZERO;
    for _ in 0..4 {
        let here = RPose::from_translation(rv(total)) * at;
        let aabb = shape.compute_aabb(&here).loosened(gap);
        let mut push = Vec3::ZERO;
        for (_, collider) in queries.intersect_aabb_conservative(aabb) {
            if collider.is_sensor() {
                continue;
            }
            let pos12 = here.inv_mul(collider.position());
            if let Ok(Some(contact)) =
                queries
                    .dispatcher
                    .contact(&pos12, shape, collider.shape(), 0.0)
                && contact.dist < -1.0e-5
            {
                // `normal1` points from it to the collider (in its own frame): back along it.
                let n = gv(here.rotation * contact.normal1);
                let depth = gap - contact.dist;
                // The deepest along each way, not their sum (two boxes of one floor).
                if push.dot(-n) < depth {
                    push += -n * (depth - push.dot(-n).max(0.0));
                }
            }
        }
        if push == Vec3::ZERO {
            break;
        }
        total += push;
        if total.length() > MOST {
            return total.clamp_length_max(MOST);
        }
    }
    total
}

fn close(a: (Vec3, Quat), b: (Vec3, Quat)) -> bool {
    // A pose read back from the scene is the pose written to it, give or take what single
    // precision keeps: a few of its steps at that distance from the origin (60 µm 900 m out),
    // and a turn of a hundredth of a degree (measured from the turn between them, which stays
    // precise near none, not from a dot product next to 1, within rounding of it). Tighter,
    // a body far out was now and then taken for moved by something else and put back, and its
    // drawing between steps started again: it jumped.
    let reach = a.0.abs().max_element().max(b.0.abs().max_element());
    let turn = (a.1 * b.1.conjugate()).xyz().length();
    a.0.distance(b.0) < 1e-4 + reach * 1e-6 && turn < 1e-4
}

fn combine(m: CombineMode) -> CoefficientCombineRule {
    match m {
        CombineMode::Average => CoefficientCombineRule::Average,
        CombineMode::Minimum => CoefficientCombineRule::Min,
        CombineMode::Multiply => CoefficientCombineRule::Multiply,
        CombineMode::Maximum => CoefficientCombineRule::Max,
    }
}

/// What a body is in the world for.
#[derive(Clone, Copy, PartialEq)]
enum BodyKind {
    Rigid(RigidBody),
    Character(CharacterController),
    /// A lone collider's body: it doesn't move.
    Static,
}

struct Body {
    handle: RigidBodyHandle,
    kind: BodyKind,
    /// The global pose last written to the scene (or read from it): anything else means
    /// something else moved the entity.
    written: (Vec3, Quat),
    /// The global matrix the last sync found it at, with `written` then: found there again
    /// (and nothing written since), it hasn't moved, without reading the pose from it.
    seen: Option<(Mat4, (Vec3, Quat))>,
    /// The poses of the last two steps, for interpolation.
    prev: (Vec3, Quat),
    curr: (Vec3, Quat),
    /// Characters: whether the last move ended on the ground, and its velocity.
    grounded: bool,
    /// What its last move touched: below, above, at its sides.
    flags: [bool; 3],
    velocity: Vec3,
    /// Its character capsule, if a character, and what it was made from.
    capsule: Option<(ColliderHandle, CharacterController, f32, u8)>,
    /// Its mass given whole to the body (its colliders weightless): with a centre of mass or
    /// inertia of its own.
    mass_set: Option<MassProperties>,
}

type ColliderMade = (Collider, (Vec3, Quat), Vec3, u8, usize, PhysicsMaterial);

/// The mesh a collider is made from: here, not here yet, or none (it has no mesh). An
/// Optimized collider's are its entity's and its children's (`Many`), each placed in its space.
enum MeshFor {
    Here(Arc<MeshData>),
    Many(Vec<(Arc<MeshData>, Mat4)>),
    Waiting,
    None,
}

impl MeshFor {
    /// What tells when the collider must be made again: its meshes (not where its children
    /// are now: a car's wheels turning don't make it again).
    fn key(&self) -> usize {
        match self {
            MeshFor::Here(m) => Arc::as_ptr(m) as usize,
            MeshFor::Many(v) => v.iter().fold(0usize, |k, (m, _)| {
                k.rotate_left(7) ^ (Arc::as_ptr(m) as usize)
            }),
            _ => 0,
        }
    }
}

/// Whether a collider is made from meshes (a mesh shape, an Optimized one, or fitting to its
/// mesh).
fn needs_mesh(c: &Collider) -> bool {
    c.fit_to_mesh
        || matches!(
            c.shape,
            ColliderShape::ConvexHull
                | ColliderShape::ConvexDecomposition
                | ColliderShape::Mesh
                | ColliderShape::Optimized
        )
}

struct ColliderEntry {
    handle: ColliderHandle,
    body: Entity,
    /// What it was made from, to see when to make it again.
    made: ColliderMade,
    /// The mesh it was made from (which one, by address), if any: a road's is made again as
    /// its spline changes, under the same name.
    mesh: usize,
    /// Its body's global matrix and its own when it was made: both the same again (and the
    /// rest), it's as it was, without its pose on the body worked out again.
    at: (Mat4, Mat4),
}

struct JointEntry {
    handle: ImpulseJointHandle,
    made: (Joint, Option<Entity>),
    /// The world anchor's body, when connected to the world.
    anchor: Option<RigidBodyHandle>,
    /// Its two bodies (the entity's first).
    bodies: (RigidBodyHandle, RigidBodyHandle),
    /// The force and torque it breaks at (0: never).
    breaks: (f32, f32),
}

/// What a joint is made from: the component without its motor and when it breaks (set on
/// the joint as it is).
fn shape_of(j: &Joint) -> Joint {
    let d = Joint::default();
    Joint {
        motor: d.motor,
        motor_speed: d.motor_speed,
        motor_target: d.motor_target,
        motor_force: d.motor_force,
        break_force: d.break_force,
        break_torque: d.break_torque,
        ..*j
    }
}

/// How fast a motor going to a target closes the gap: its speed, a second, is this many
/// times what's left (it slows as it gets there), up to the motor's speed.
const SERVO_RATE: f32 = 10.0;
/// How firmly a motor keeps its speed (as far as its force allows).
const MOTOR_STIFFNESS: f32 = 1000.0;

/// A joint that broke: held its bodies harder than it was asked to break at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointBreak {
    /// The joint's entity.
    pub entity: Entity,
    /// What it held with as it broke: newtons, newton-meters.
    pub force: f32,
    pub torque: f32,
}

/// How a script pushes a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForceMode {
    /// Newtons, over the next step.
    Force,
    /// At once (newton-seconds).
    Impulse,
    /// Meters per second², whatever the mass (radians per second² for a torque).
    Acceleration,
    /// Meters per second at once, whatever the mass (radians per second for a torque).
    VelocityChange,
}

/// When two colliders' contact changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactPhase {
    Enter,
    Stay,
    Exit,
}

/// Two entities touching (their colliders' entities), seen from `entity`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact {
    pub entity: Entity,
    pub other: Entity,
    pub phase: ContactPhase,
    /// A trigger was one of the two: an overlap, not a collision.
    pub trigger: bool,
    /// Where they touch and the normal there (towards `entity`), when known.
    pub point: Vec3,
    pub normal: Vec3,
    /// How hard they hit (on entering): the impulse that pushed them apart, in newton
    /// seconds (mass × change of speed).
    pub impulse: f32,
    /// How fast the other came at `entity` there, just before they touched (the other's
    /// velocity at the point less this one's), on entering.
    pub relative_velocity: Vec3,
}

/// Which pairs a collider takes part in. Rapier leaves out kinematic bodies against static
/// colliders and each other; triggers take those too (a pair counts when either collider
/// allows it), so characters and kinematic bodies walk into static trigger zones, while they
/// still move over the static floor without collision events.
fn collision_types(trigger: bool) -> ActiveCollisionTypes {
    if trigger {
        ActiveCollisionTypes::default()
            | ActiveCollisionTypes::KINEMATIC_FIXED
            | ActiveCollisionTypes::KINEMATIC_KINEMATIC
    } else {
        ActiveCollisionTypes::default()
    }
}

/// What a ray or a shape cast hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub entity: Entity,
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f32,
}

/// What a character's move did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CharacterMove {
    /// How far it went.
    pub moved: Vec3,
    pub grounded: bool,
    /// What it touched: below (the ground), above (a ceiling), at its sides (walls).
    pub below: bool,
    pub above: bool,
    pub sides: bool,
    /// What it ran into on the way, one hit per collider (the first time it met it).
    pub hits: Vec<Hit>,
}

/// A shape for casts and overlaps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum QueryShape {
    Sphere(f32),
    /// Half its size on each axis.
    Box(Vec3),
    /// The centres of its two ends, and its radius.
    Capsule(Vec3, Vec3, f32),
}

impl QueryShape {
    /// Its shape, and where it is (the capsule's ends are where they say; the others are at
    /// `at`, turned by `rot`).
    fn placed(self, at: Vec3, rot: Quat) -> (SharedShape, Vec3, Quat) {
        match self {
            QueryShape::Sphere(r) => (SharedShape::ball(r.max(1e-4)), at, rot),
            QueryShape::Box(h) => {
                let h = h.abs().max(Vec3::splat(1e-4));
                (SharedShape::cuboid(h.x, h.y, h.z), at, rot)
            }
            QueryShape::Capsule(a, b, r) => {
                let axis = b - a;
                let len = axis.length();
                let rot = if len < 1e-6 {
                    Quat::IDENTITY
                } else {
                    Quat::from_rotation_arc(Vec3::Y, axis / len)
                };
                (
                    SharedShape::capsule_y((len * 0.5).max(1e-5), r.max(1e-4)),
                    (a + b) * 0.5,
                    rot,
                )
            }
        }
    }
}

/// Colliders run the pair filter (`Ignore`) so that scripts can make pairs of entities pass
/// through each other.
const HOOKS: ActiveHooks =
    ActiveHooks::FILTER_CONTACT_PAIRS.union(ActiveHooks::FILTER_INTERSECTION_PAIR);
/// Mesh colliders' contacts are looked at too (`smooth_seams`).
const MESH_HOOKS: ActiveHooks = HOOKS.union(ActiveHooks::MODIFY_SOLVER_CONTACTS);

/// How far below a mesh's face (through an edge ahead) a body may be and still roll onto it:
/// it's level with what the body's on (a seam between two tiles), not a step it runs into.
/// A rolling body sinks a few millimetres into what it rolls on, between contact updates.
const SEAM_STEP: f32 = 0.01;

/// Seams between static mesh colliders laid side by side (a course of tiles, a road's pieces).
/// Each collider is a mesh of its own, so the next one's edge has no neighbour to say it's
/// level with the floor: a body rolling across meets it ahead, leaning back against it, and
/// the edge, held where it touched, turns down into the floor with the body until it seems
/// to sink and is kicked up. An edge (or corner) ahead whose face there is level with the
/// body's underside is taken as that face, under the body: it rolls on. A face standing
/// higher is a step, and stops it; an edge behind it (rolling off) is left as it is.
fn smooth_seams(c: &mut ContactModificationContext) {
    use rapier3d::parry::bounding_volume::Aabb;
    use rapier3d::parry::query::PointQuery;
    let (colliders, bodies) = (c.colliders, c.bodies);
    let fixed =
        |h: Option<RigidBodyHandle>| h.and_then(|h| bodies.get(h)).is_none_or(|b| b.is_fixed());
    let (Some(c1), Some(c2)) = (colliders.get(c.collider1), colliders.get(c.collider2)) else {
        return;
    };
    let (mesh, at, shape, other, first) = match (c1.shape().as_trimesh(), c2.shape().as_trimesh()) {
        (Some(m), _) if fixed(c.rigid_body1) => (m, *c1.position(), c2, c.rigid_body2, true),
        (_, Some(m)) if fixed(c.rigid_body2) => (m, *c2.position(), c1, c.rigid_body1, false),
        _ => return,
    };
    let Some(other) = other.and_then(|h| bodies.get(h)).filter(|b| b.is_dynamic()) else {
        return;
    };
    let Some(support) = shape.shape().as_support_map() else {
        return;
    };
    let Some(m) = c.rigid_mut() else {
        return;
    };
    // From the mesh to the body.
    let n = if first { *m.normal } else { -*m.normal };
    let Some(contact) = m.solver_contacts.first() else {
        return;
    };
    let point = if first {
        contact.anchor1
    } else {
        contact.anchor2
    };
    let local = at.inverse_transform_point(point);
    // The faces there (two-sided: each facing the body), the one it leans least from.
    let r = 1e-3;
    let around = Aabb::new(local - RVec::splat(r), local + RVec::splat(r));
    let mut best: Option<(f32, RVec)> = None;
    for i in mesh.bvh().intersect_aabb(&around) {
        let tri = mesh.triangle(i);
        if tri.distance_to_local_point(local, true) > r {
            continue;
        }
        let Some(face) = tri.normal() else {
            continue;
        };
        let mut face = at.rotation * face;
        if face.dot(n) < 0.0 {
            face = -face;
        }
        let d = face.dot(n);
        if best.is_none_or(|(b, _)| d > b) {
            best = Some((d, face));
        }
    }
    let Some((d, face)) = best else {
        return;
    };
    let lean = n - face * d;
    // On the face already.
    if lean.length() < 1e-3 {
        return;
    }
    // Only an edge ahead, pushing back against the way the body goes (its centre: where a
    // rolling body touches, it stands still).
    if lean.dot(other.linvel()) >= 0.0 {
        return;
    }
    // The body's underside, against that face, and how far above it it is.
    let under = support.support_point(shape.position(), -face);
    let gap = (under - point).dot(face);
    if gap < -SEAM_STEP {
        return;
    }
    *m.normal = if first { face } else { -face };
    // One point under it, as on a face.
    m.solver_contacts.truncate(1);
    for contact in m.solver_contacts.iter_mut() {
        let on = under - face * gap;
        let (a1, a2) = if first { (on, under) } else { (under, on) };
        contact.anchor1 = a1;
        contact.anchor2 = a2;
        contact.dist = gap;
    }
}

/// The pairs of entities (by their bits, the smaller first) that don't touch.
struct Ignore<'a>(&'a HashSet<(u64, u64)>);

fn pair_key(a: u64, b: u64) -> (u64, u64) {
    (a.min(b), a.max(b))
}

impl Ignore<'_> {
    fn ignored(&self, c: &PairFilterContext) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let collider = |h: ColliderHandle| c.colliders.get(h).map(|x| x.user_data as u64);
        let body = |h: Option<RigidBodyHandle>| {
            h.and_then(|h| c.bodies.get(h))
                .map(|b| b.user_data as u64)
                .filter(|&u| u != 0)
        };
        let pairs = [
            (collider(c.collider1), collider(c.collider2)),
            (body(c.rigid_body1), body(c.rigid_body2)),
            (collider(c.collider1), body(c.rigid_body2)),
            (body(c.rigid_body1), collider(c.collider2)),
        ];
        pairs.into_iter().any(|p| match p {
            (Some(a), Some(b)) => self.0.contains(&pair_key(a, b)),
            _ => false,
        })
    }
}

impl PhysicsHooks for Ignore<'_> {
    fn filter_contact_pair(&self, c: &PairFilterContext) -> Option<SolverFlags> {
        (!self.ignored(c)).then_some(SolverFlags::COMPUTE_RIGID_IMPULSES)
    }

    fn modify_solver_contacts(&self, c: &mut ContactModificationContext) {
        smooth_seams(c);
    }

    fn filter_intersection_pair(&self, c: &PairFilterContext) -> bool {
        !self.ignored(c)
    }
}

/// How busy the world is, for the Stats overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhysicsStats {
    pub bodies: usize,
    pub colliders: usize,
    pub joints: usize,
    pub contacts: usize,
    pub step_time: Duration,
}

/// Collision events as Rapier reports them during a step.
#[derive(Default)]
struct Collector(Mutex<Vec<CollisionEvent>>);

impl EventHandler for Collector {
    fn handle_collision_event(
        &self,
        _bodies: &RigidBodySet,
        _colliders: &ColliderSet,
        event: CollisionEvent,
        _pair: Option<&ContactPair>,
    ) {
        if let Ok(mut v) = self.0.lock() {
            v.push(event);
        }
    }

    fn handle_contact_force_event(
        &self,
        _dt: f32,
        _bodies: &RigidBodySet,
        _colliders: &ColliderSet,
        _pair: &ContactPair,
        _total_force_magnitude: f32,
    ) {
    }

    fn handle_soft_body_tear_event(
        &self,
        _soft_bodies: &rapier3d::dynamics::SoftBodySet,
        _event: &rapier3d::dynamics::SoftBodyTearEvent,
    ) {
    }
}

/// A scene's physics world.
/// A terrain's ground in the physics: its body, its heightfield, what it was made from.
struct TerrainEntry {
    body: RigidBodyHandle,
    collider: ColliderHandle,
    made: (u64, [f32; 3], u8),
}

/// A cloth as physics moves it, what it was made from (its mesh, how it's held) and where
/// its particles were the step before (drawn between the two).
struct ClothEntry {
    sim: cloth::ClothSim,
    made: (usize, ClothPins, u32),
    prev: Vec<Vec3>,
    revision: u64,
}

pub struct Physics {
    world: rapier3d::pipeline::PhysicsWorld,
    settings: PhysicsSettings,
    bodies: umbara_scene::EntityMap<Body>,
    colliders: umbara_scene::EntityMap<ColliderEntry>,
    owners: HashMap<ColliderHandle, Entity>,
    joints: HashMap<Entity, JointEntry>,
    meshes: HashMap<String, Arc<MeshData>>,
    wanted: HashSet<String>,
    /// Colliders that can't be made as they ask (a mesh shape with no mesh on its entity),
    /// for the host to tell; and the entities told about already.
    problems: Vec<String>,
    told: HashSet<Entity>,
    /// What `sync` works with, kept for the next.
    scratch: SyncScratch,
    /// Physics materials by reference, as the host provided them.
    materials: HashMap<String, PhysicsMaterial>,
    wanted_materials: HashSet<String>,
    collector: Collector,
    /// Pairs of entities scripts made pass through each other (`Ignore`).
    ignored: HashSet<(u64, u64)>,
    /// Rigid bodies' wheels (Wheel Colliders under them), by body.
    vehicles: HashMap<Entity, vehicles::Vehicle>,
    /// Colliders may have come since queries last saw the world (a scene loaded, an entity
    /// instantiated): queries bring them in first.
    stale: bool,
    /// Pairs touching after the last step: (a, b, trigger), a before b.
    touching: HashSet<(Entity, Entity, bool)>,
    /// Entities a collider was taken from (made again, or removed) since the last step's
    /// contacts: the old collider's end can't name them, so their pairs are checked then.
    remade: HashSet<Entity>,
    /// A compound body's pairs (its entity, the other collider's entity, trigger), and how
    /// many of its colliders make each: it hears of a pair as one, on its own entity too.
    body_touching: HashMap<(Entity, Entity, bool), u32>,
    /// Which body each collider's entity is part of (when it isn't its own).
    body_of: HashMap<Entity, Entity>,
    /// The moving bodies' velocities before the step (linear, angular, centre of mass), for
    /// how fast things hit.
    before: HashMap<RigidBodyHandle, (Vec3, Vec3, Vec3)>,
    /// Bodies forces were added to: forces last one step.
    forced: HashSet<RigidBodyHandle>,
    /// Terrains' ground: a static body and a heightfield each, and what it was made from (its
    /// data's change, where it is, its layer).
    terrains: HashMap<Entity, TerrainEntry>,
    /// The scene's cloths, by entity.
    cloths: HashMap<Entity, ClothEntry>,
    /// The joints that broke this step.
    broken: Vec<JointBreak>,
    stats: PhysicsStats,
}

impl Default for Physics {
    fn default() -> Self {
        Physics::new(PhysicsSettings::default())
    }
}

impl Physics {
    pub fn new(settings: PhysicsSettings) -> Physics {
        Physics {
            world: rapier3d::pipeline::PhysicsWorld::new(),
            settings,
            bodies: Default::default(),
            colliders: Default::default(),
            owners: HashMap::new(),
            joints: HashMap::new(),
            meshes: HashMap::new(),
            wanted: HashSet::new(),
            problems: Vec::new(),
            told: HashSet::new(),
            scratch: SyncScratch::default(),
            materials: HashMap::new(),
            wanted_materials: HashSet::new(),
            collector: Collector::default(),
            ignored: HashSet::new(),
            stale: true,
            vehicles: HashMap::new(),
            touching: HashSet::new(),
            remade: HashSet::new(),
            body_touching: HashMap::new(),
            body_of: HashMap::new(),
            before: HashMap::new(),
            forced: HashSet::new(),
            terrains: HashMap::new(),
            cloths: HashMap::new(),
            broken: Vec::new(),
            stats: PhysicsStats::default(),
        }
    }

    pub fn settings(&self) -> &PhysicsSettings {
        &self.settings
    }

    /// New settings (the layer matrix reaches colliders as they're made again: those whose
    /// layers' masks changed are, on the next sync).
    pub fn set_settings(&mut self, settings: PhysicsSettings) {
        self.settings = settings;
    }

    pub fn gravity(&self) -> Vec3 {
        self.settings.gravity
    }

    /// Makes two entities' colliders pass through each other (and their bodies'), or touch
    /// again. Also for characters' moves, and triggers.
    pub fn ignore_collision(&mut self, a: Entity, b: Entity, ignore: bool) {
        let key = pair_key(a.to_bits().get(), b.to_bits().get());
        let changed = if ignore {
            self.ignored.insert(key)
        } else {
            self.ignored.remove(&key)
        };
        if changed {
            for e in [a, b] {
                self.wake(e);
            }
        }
    }

    pub fn is_ignoring(&self, a: Entity, b: Entity) -> bool {
        self.ignored
            .contains(&pair_key(a.to_bits().get(), b.to_bits().get()))
    }

    /// Whether two layers collide, changed while playing: the colliders there now follow at
    /// once.
    pub fn set_layers_collide(&mut self, a: u8, b: u8, on: bool) {
        if self.settings.collides(a, b) == on {
            return;
        }
        self.settings.set_collides(a, b, on);
        let handles: Vec<ColliderHandle> = self.world.colliders.iter().map(|(h, _)| h).collect();
        for h in handles {
            let Some(c) = self.world.colliders.get(h) else {
                continue;
            };
            let layer = c
                .collision_groups()
                .memberships
                .bits()
                .trailing_zeros()
                .min(31) as u8;
            if layer != (a & 31) && layer != (b & 31) {
                continue;
            }
            let groups = self.groups(layer);
            let parent = c.parent();
            if let Some(c) = self.world.colliders.get_mut(h) {
                c.set_collision_groups(groups);
            }
            if let Some(b) = parent.and_then(|p| self.world.bodies.get_mut(p)) {
                b.wake_up(true);
            }
        }
    }

    fn wake(&mut self, e: Entity) {
        let handle = self.bodies.get(&e).map(|b| b.handle).or_else(|| {
            self.colliders
                .get(&e)
                .and_then(|c| self.world.colliders.get(c.handle))
                .and_then(|c| c.parent())
        });
        if let Some(b) = handle.and_then(|h| self.world.bodies.get_mut(h)) {
            b.wake_up(true);
        }
    }

    /// Whether a collider belongs to an entity `e` was made to pass through.
    fn ignored_by(&self, e: Entity, c: &rapier3d::prelude::Collider) -> bool {
        if self.ignored.is_empty() {
            return false;
        }
        let me = e.to_bits().get();
        let other = c.user_data as u64;
        let body = c
            .parent()
            .and_then(|p| self.world.bodies.get(p))
            .map(|b| b.user_data as u64);
        self.ignored.contains(&pair_key(me, other))
            || body.is_some_and(|b| self.ignored.contains(&pair_key(me, b)))
    }

    pub fn set_gravity(&mut self, g: Vec3) {
        self.settings.gravity = g;
    }

    /// The meshes colliders need (mesh shapes, fitting to a mesh) that weren't provided yet.
    pub fn wanted_meshes(&mut self) -> Vec<String> {
        self.wanted.drain().collect()
    }

    /// A mesh by its reference, for the colliders that need it.
    pub fn provide_mesh(&mut self, r: &str, mesh: Arc<MeshData>) {
        // Colliders waiting for it are made on the next sync, or by the next query.
        self.meshes.insert(r.to_owned(), mesh);
        self.stale = true;
    }

    /// Asks for the meshes the scene's colliders are made from (`wanted_meshes`), making
    /// nothing yet: a host that provides them before the first step has those colliders from
    /// the start, for the first step's queries too (a car's wheels finding the road).
    pub fn ask_meshes(&mut self, scene: &Scene) {
        for e in scene.active_with::<Collider>() {
            if let Some(c) = scene.get::<Collider>(e).filter(|c| c.enabled) {
                let _ = self.meshes_for(scene, e, &c);
            }
        }
    }

    /// What's wrong with colliders since the last call (each said once): a mesh shape on an
    /// entity with no mesh collides with nothing.
    pub fn take_problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.problems)
    }

    /// The physics materials colliders name that weren't provided yet.
    pub fn wanted_materials(&mut self) -> Vec<String> {
        self.wanted_materials.drain().collect()
    }

    /// A physics material by its reference (colliders using it are made again with it).
    pub fn provide_material(&mut self, r: &str, material: PhysicsMaterial) {
        self.materials.insert(r.to_owned(), material);
    }

    /// The physics material a collider touches with: its own, or the settings' default, as
    /// provided (the default values until then).
    fn material_of(&mut self, c: &Collider) -> PhysicsMaterial {
        let r = if c.material.is_none() {
            &self.settings.default_material
        } else {
            &c.material
        };
        if r.is_none() {
            return PhysicsMaterial::default();
        }
        match self.materials.get(&r.0) {
            Some(m) => *m,
            None => {
                self.wanted_materials.insert(r.0.clone());
                PhysicsMaterial::default()
            }
        }
    }

    pub fn stats(&self) -> PhysicsStats {
        PhysicsStats {
            bodies: self.bodies.len(),
            colliders: self.colliders.len(),
            joints: self.joints.len(),
            contacts: self.touching.len(),
            ..self.stats
        }
    }

    /// The entity a collider belongs to.
    fn owner(&self, h: ColliderHandle) -> Option<Entity> {
        self.owners.get(&h).copied()
    }

    /// Forgets whose collider `h` is (it's being removed): its entity's pairs are checked
    /// after the next step.
    fn disown(&mut self, h: ColliderHandle) {
        if let Some(e) = self.owners.remove(&h) {
            self.remade.insert(e);
        }
    }

    // ---- Keeping the world in line with the scene ----

    /// Brings the world in line with the scene: bodies, colliders and joints made, changed
    /// or removed as their components are, and entities something else moved put where they
    /// now are.
    pub fn sync(&mut self, scene: &Scene) {
        // The bodies the scene wants (a character controller over a rigid body).
        // (Maps by entity hashed quickly: this runs every step; nothing here goes in a map's
        // order.)
        // (Its maps and lists kept from step to step: thousands of entries, not grown again.)
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        let SyncScratch {
            want,
            above,
            found,
            colliders,
            keep,
            per_body,
            known,
            globals,
        } = &mut scratch;
        for e in scene.active_with::<RigidBody>() {
            if let Some(rb) = scene.get::<RigidBody>(e).filter(|r| r.enabled) {
                want.insert(e, BodyKind::Rigid(rb));
            }
        }
        for e in scene.active_with::<CharacterController>() {
            if let Some(c) = scene.get::<CharacterController>(e).filter(|c| c.enabled) {
                want.insert(e, BodyKind::Character(c));
            }
        }
        // Colliders, each on the nearest body above it (or on a static body of its own), in
        // hierarchy order. What's above each (whether it's active, its nearest rigid body) is
        // found once for all the colliders under one parent (a track's tiles).
        found.extend(
            scene
                .world()
                .query::<(Entity, &Collider)>()
                .iter()
                .filter(|(_, c)| c.enabled)
                .map(|(e, c)| (e, c.clone(), None)),
        );
        found.retain_mut(|(e, _, owner)| {
            let a = above_of(scene, want, above, *e);
            *owner = a.rigid;
            a.active
        });
        scene.sort_in_hierarchy_order_by(found, |f| f.0);
        for (e, c, owner) in found.drain(..) {
            match owner {
                Some(b) => colliders.push((e, c, b)),
                None if want.contains_key(&e) => {}
                None => {
                    want.insert(e, BodyKind::Static);
                    colliders.push((e, c, e));
                }
            }
        }
        // Bodies gone, or of another kind now. Everything here goes in a set order (the
        // scene's), never a map's: the same scene makes the same world, step for step.
        let mut gone: Vec<Entity> = self
            .bodies
            .iter()
            .filter(|(e, b)| {
                want.get(e)
                    .is_none_or(|k| std::mem::discriminant(k) != std::mem::discriminant(&b.kind))
            })
            .map(|(e, _)| *e)
            .collect();
        gone.sort_by_key(|e| e.to_bits());
        for e in gone {
            self.remove_body(e);
        }
        // Colliders gone.
        keep.extend(colliders.iter().map(|(e, _, _)| *e));
        let mut stale: Vec<Entity> = self
            .colliders
            .keys()
            .filter(|e| !keep.contains(e))
            .copied()
            .collect();
        stale.sort_by_key(|e| e.to_bits());
        for e in stale {
            self.remove_collider(e);
        }
        // Bodies: made, or kept in line.
        for (_, _, b) in colliders.iter() {
            *per_body.entry(*b).or_insert(0) += 1;
        }
        // Where each body and collider is, worked out once (a static collider is its own
        // body: asked for three times), each matrix from its parent's.
        let mut matrices = Matrices { scene, known };
        let mut placed = |m: &mut Matrices, e: Entity| {
            *globals
                .entry(e)
                .or_insert_with(|| placed_at(scene, e, m.of(e)))
        };
        // In hierarchy order: the same scene makes the same world.
        let mut bodies: Vec<Entity> = want.keys().copied().collect();
        scene.sort_in_hierarchy_order(&mut bodies);
        for e in bodies {
            let Some(&kind) = want.get(&e) else {
                continue;
            };
            let m = matrices.of(e);
            // Where the last sync found it, nothing written since and the same kind: as it was.
            if let BodyKind::Rigid(_) | BodyKind::Static = kind
                && let Some(body) = self.bodies.get(&e)
                && body.kind == kind
                && body.seen == Some((m, body.written))
            {
                continue;
            }
            let (p, r, s) = placed(&mut matrices, e);
            match self.bodies.get_mut(&e) {
                None => self.make_body(e, kind, (p, r)),
                Some(body) => {
                    let moved = !close(body.written, (p, r));
                    if let Some(rb) = self.world.bodies.get_mut(body.handle) {
                        if body.kind != kind {
                            body.kind = kind;
                            if let BodyKind::Rigid(c) = kind {
                                apply_rigid(rb, &c);
                            }
                        }
                        if moved {
                            if rb.body_type() == RigidBodyType::KinematicPositionBased {
                                rb.set_next_kinematic_position(pose(p, r));
                            } else {
                                rb.set_position(pose(p, r), true);
                            }
                            body.written = (p, r);
                            body.prev = (p, r);
                            body.curr = (p, r);
                        }
                    }
                }
            }
            if let Some(body) = self.bodies.get_mut(&e) {
                body.seen = Some((m, body.written));
            }
            if let BodyKind::Character(c) = kind {
                self.sync_capsule(e, c, s.abs().max_element().max(1e-3), scene.layer(e));
            }
        }
        // Colliders: made again when anything they're made from changed.
        let mut fresh = Vec::new();
        for (e, c, b) in colliders.drain(..) {
            let material = self.material_of(&c);
            let mesh = self.meshes_for(scene, e, &c);
            if matches!(mesh, MeshFor::None)
                && matches!(
                    c.shape,
                    ColliderShape::ConvexHull
                        | ColliderShape::ConvexDecomposition
                        | ColliderShape::Mesh
                        | ColliderShape::Optimized
                )
                && self.told.insert(e)
            {
                let below = if c.shape == ColliderShape::Optimized || scene.children(e).is_empty() {
                    ""
                } else {
                    " (a placed model's meshes are on the entities under it: put the collider on those)"
                };
                self.problems.push(format!(
                    "{}: its Collider ({:?}) has no mesh to be made from{below}: it collides with nothing",
                    scene.name(e),
                    c.shape
                ));
            }
            let mesh_key = mesh.key();
            let Some(body) = self.bodies.get(&b) else {
                continue;
            };
            let at = (matrices.of(b), matrices.of(e));
            let count = per_body.get(&b).copied().unwrap_or(1);
            let layer = scene.layer(e);
            // Where it was made, as it was made: nothing to work out.
            if self.colliders.get(&e).is_some_and(|x| {
                x.at == at
                    && x.body == b
                    && x.mesh == mesh_key
                    && x.made.0 == c
                    && x.made.3 == layer
                    && x.made.4 == count
                    && x.made.5 == material
            }) {
                continue;
            }
            let (bp, br, _) = placed(&mut matrices, b);
            let (p, r, s) = placed(&mut matrices, e);
            // Its pose on the body.
            let rel_r = (br.inverse() * r).normalize();
            let rel_p = br.inverse() * (p - bp) + rel_r * (c.center * s);
            let made = (c.clone(), (rel_p, rel_r), s, layer, count, material);
            if let Some(x) = self.colliders.get_mut(&e)
                && same_collider(&x.made, &made)
                && x.body == b
                && x.mesh == mesh_key
            {
                x.at = at;
                continue;
            }
            let handle = body.handle;
            let mass = match body.kind {
                BodyKind::Rigid(rb) => Some(rb.mass.max(1e-3) / count as f32),
                _ => None,
            };
            self.remove_collider(e);
            let Some(shape) = Self::shape(&c, s, mesh) else {
                continue;
            };
            let hooks = if shape.as_trimesh().is_some() {
                MESH_HOOKS
            } else {
                HOOKS
            };
            let mut builder = ColliderBuilder::new(shape)
                .position(pose(rel_p, rel_r))
                .sensor(c.is_trigger)
                .friction(material.friction.max(0.0))
                .restitution(material.bounciness.clamp(0.0, 1.0))
                .friction_combine_rule(combine(material.friction_combine))
                .restitution_combine_rule(combine(material.bounce_combine))
                .collision_groups(self.groups(scene.layer(e)))
                .active_events(ActiveEvents::COLLISION_EVENTS)
                .active_hooks(hooks)
                .active_collision_types(collision_types(c.is_trigger))
                .user_data(u128::from(e.to_bits().get()));
            if let Some(m) = mass {
                builder = builder.mass(m);
            }
            let h = self.world.insert_collider(builder.build(), Some(handle));
            fresh.push(h);
            self.owners.insert(h, e);
            self.colliders.insert(
                e,
                ColliderEntry {
                    handle: h,
                    body: b,
                    made,
                    mesh: mesh_key,
                    at,
                },
            );
        }
        self.sync_terrains(scene);
        self.sync_mass();
        // New colliders are found by queries (a raycast, a character's move) at once, not
        // from the next step on: a character placed on a floor made this frame stands on it.
        // Their contacts still start in the step (as new ones).
        for h in fresh {
            if let Some(co) = self.world.colliders.get(h) {
                let aabb = co.compute_aabb();
                self.world
                    .broad_phase
                    .set_aabb(&self.world.integration_parameters, h, aabb);
            }
        }
        self.sync_joints(scene);
        self.sync_wheels(scene);
        self.scratch = scratch;
    }

    /// Bodies with a centre of mass or inertia of their own: what their colliders would give
    /// them (their mass shared among them), with those put in its place, on the body; the
    /// colliders weigh nothing then. Bodies back to their colliders' have their weight back.
    ///
    /// The others' colliders weigh their share of its mass, kept up as the mass changes
    /// while playing (a collider is set again only when its share is another).
    fn sync_mass(&mut self) {
        // Static bodies (most, in a scene of scenery) have nothing to do here.
        let mut entities: Vec<Entity> = self
            .bodies
            .iter()
            .filter(|(_, b)| {
                b.mass_set.is_some()
                    || matches!(b.kind, BodyKind::Rigid(rb) if rb.body_type == BodyType::Dynamic)
            })
            .map(|(e, _)| *e)
            .collect();
        entities.sort_by_key(|e| e.to_bits());
        let mut on_body = self.attached_colliders(&entities);
        for e in entities {
            let Some(body) = self.bodies.get(&e) else {
                continue;
            };
            let rb = match body.kind {
                BodyKind::Rigid(rb) if rb.body_type == BodyType::Dynamic => rb,
                _ if body.mass_set.is_none() => continue,
                BodyKind::Rigid(rb) => rb,
                _ => RigidBody::default(),
            };
            let own = !rb.auto_center_of_mass || !rb.auto_inertia;
            let handle = body.handle;
            let attached = on_body.remove(&e).unwrap_or_default();
            let each = rb.mass.max(1e-3) / attached.len().max(1) as f32;
            if !own {
                // Setting the same mass again changes nothing (Rapier sees it's the same).
                for h in &attached {
                    if let Some(co) = self.world.colliders.get_mut(*h) {
                        co.set_mass(each);
                    }
                }
                if body.mass_set.is_some() {
                    if let Some(b) = self.world.bodies.get_mut(handle) {
                        b.set_additional_mass_properties(MassProperties::default(), true);
                    }
                    if let Some(b) = self.bodies.get_mut(&e) {
                        b.mass_set = None;
                    }
                }
                continue;
            }
            // What the colliders give, as if each weighed its share.
            let mut from_shapes = MassProperties::default();
            for h in &attached {
                if let Some(co) = self.world.colliders.get(*h) {
                    let mut m = co.shape().mass_properties(1.0);
                    m.set_mass(each, true);
                    let at = co.position_wrt_parent().copied().unwrap_or_default();
                    from_shapes += m.transform_by(&at);
                }
            }
            let com = if rb.auto_center_of_mass {
                from_shapes.local_com
            } else {
                rv(rb.center_of_mass)
            };
            let want = if rb.auto_inertia {
                MassProperties::with_principal_inertia_frame(
                    com,
                    rb.mass.max(1e-3),
                    from_shapes.principal_inertia(),
                    from_shapes.principal_inertia_local_frame,
                )
            } else {
                MassProperties::new(
                    com,
                    rb.mass.max(1e-3),
                    rv(rb.inertia.max(Vec3::splat(1e-6))),
                )
            };
            for h in &attached {
                if let Some(co) = self.world.colliders.get_mut(*h)
                    && co.mass() != 0.0
                {
                    co.set_mass(0.0);
                }
            }
            if body.mass_set != Some(want) {
                if let Some(b) = self.world.bodies.get_mut(handle) {
                    b.set_additional_mass_properties(want, true);
                    b.recompute_mass_properties_from_colliders(&self.world.colliders);
                }
                if let Some(b) = self.bodies.get_mut(&e) {
                    b.mass_set = Some(want);
                }
            }
        }
    }

    /// Each body's colliders (not a character's capsule), in the order of their handles.
    /// Gathered once for all the bodies, not looked for among all the colliders body by body.
    fn attached_colliders(&self, of: &[Entity]) -> umbara_scene::EntityMap<Vec<ColliderHandle>> {
        let mut out: umbara_scene::EntityMap<Vec<ColliderHandle>> =
            of.iter().map(|&e| (e, Vec::new())).collect();
        for c in self.colliders.values() {
            if let Some(v) = out.get_mut(&c.body) {
                v.push(c.handle);
            }
        }
        for v in out.values_mut() {
            v.sort_by_key(|h| h.into_raw_parts());
        }
        out
    }

    /// A character's capsule, made again when its controller, scale or layer changed.
    fn sync_capsule(&mut self, e: Entity, c: CharacterController, scale: f32, layer: u8) {
        let Some(body) = self.bodies.get(&e) else {
            return;
        };
        if let Some((_, made, s, l)) = body.capsule
            && made == c
            && (s - scale).abs() < 1e-6
            && l == layer
        {
            return;
        }
        let handle = body.handle;
        let old = body.capsule.map(|(h, ..)| h);
        let radius = (c.radius * scale).max(1e-3);
        let half = ((c.height * 0.5 * scale) - radius).max(0.0);
        let shape = ColliderBuilder::capsule_y(half, radius)
            .position(pose(c.center * scale, Quat::IDENTITY))
            .collision_groups(self.groups(layer))
            .active_events(ActiveEvents::COLLISION_EVENTS)
            .active_hooks(HOOKS)
            .user_data(u128::from(e.to_bits().get()))
            .build();
        if let Some(old) = old {
            self.disown(old);
            self.world.remove_collider(old);
        }
        let h = self.world.insert_collider(shape, Some(handle));
        self.owners.insert(h, e);
        if let Some(b) = self.bodies.get_mut(&e) {
            b.capsule = Some((h, c, scale, layer));
        }
    }

    fn groups(&self, layer: u8) -> InteractionGroups {
        InteractionGroups::new(
            Group::from_bits_truncate(1 << (layer & 31)),
            Group::from_bits_truncate(self.settings.mask(layer)),
            InteractionTestMode::And,
        )
    }

    /// The mesh `e`'s collider is made from: its spline's (a road's), or its renderer's.
    /// Generated ones are read afresh each time, as they're made again (under the same name)
    /// when what they come from changes; the others are asked for once.
    fn mesh_of(&mut self, scene: &Scene, e: Entity) -> MeshFor {
        let Some(r) = umbara_scene::spline::renderer_mesh(scene, e)
            .or_else(|| scene.get::<MeshRenderer>(e).map(|m| m.mesh.0))
        else {
            return MeshFor::None;
        };
        if umbara_assets::generated::is_generated(&r) {
            let name = r.split('@').next().unwrap_or(&r);
            return match umbara_assets::generated::mesh(name) {
                Some(m) => {
                    self.meshes.insert(r, m.clone());
                    MeshFor::Here(m)
                }
                None => MeshFor::Waiting,
            };
        }
        match self.meshes.get(&r) {
            Some(m) => MeshFor::Here(m.clone()),
            None => {
                self.wanted.insert(r);
                MeshFor::Waiting
            }
        }
    }

    /// What `e`'s collider is made from: its mesh, an Optimized one's meshes, or nothing.
    fn meshes_for(&mut self, scene: &Scene, e: Entity, c: &Collider) -> MeshFor {
        if c.shape == ColliderShape::Optimized {
            self.tree_meshes(scene, e, c.mesh_layers)
        } else if needs_mesh(c) {
            self.mesh_of(scene, e)
        } else {
            MeshFor::None
        }
    }

    /// The meshes of `e` and of what's under it on the `layers` (not under another body),
    /// each with its place in `e`'s space; waiting while any is.
    fn tree_meshes(&mut self, scene: &Scene, e: Entity, layers: u32) -> MeshFor {
        let to_local = scene.global_matrix(e).inverse();
        let mut out = Vec::new();
        let mut waiting = false;
        for d in tree_parts(scene, e, layers) {
            match self.mesh_of(scene, d) {
                MeshFor::Here(m) => out.push((m, to_local * scene.global_matrix(d))),
                MeshFor::Waiting => waiting = true,
                _ => {}
            }
        }
        if waiting {
            MeshFor::Waiting
        } else if out.is_empty() {
            MeshFor::None
        } else {
            MeshFor::Many(out)
        }
    }

    /// The shape a collider has, scaled; `None` when the mesh it needs isn't there yet.
    fn shape(c: &Collider, s: Vec3, mesh: MeshFor) -> Option<SharedShape> {
        // Meshes are scaled with their signs (a negative scale mirrors them); the other
        // shapes are the same either way round.
        let mirror = signed_scale(s);
        let s = s.abs().max(Vec3::splat(1e-4));
        if c.shape == ColliderShape::Optimized {
            let parts = match mesh {
                MeshFor::Many(v) => v,
                MeshFor::Here(m) => vec![(m, Mat4::IDENTITY)],
                _ => return None,
            };
            let (points, tris) = merged(&parts, mirror);
            return optimized::shape(&points, &tris, c.parts, c.faces);
        }
        let mesh = match mesh {
            MeshFor::Here(m) => Some(m),
            _ => None,
        };
        let needs_mesh = matches!(
            c.shape,
            ColliderShape::ConvexHull | ColliderShape::ConvexDecomposition | ColliderShape::Mesh
        );
        if needs_mesh {
            let m = mesh?;
            let points: Vec<RVec> = m
                .positions
                .iter()
                .map(|p| rv(Vec3::from_array(*p) * mirror))
                .collect();
            let tris = facing_out(m.indices.as_chunks::<3>().0.to_vec(), mirror);
            return match c.shape {
                ColliderShape::ConvexHull => SharedShape::convex_hull(&points),
                ColliderShape::ConvexDecomposition => {
                    Some(SharedShape::convex_decomposition(&points, &tris))
                }
                // Contacts at the edges between its triangles take their neighbours'
                // normals into account: a ball rolled across a flat floor of many triangles
                // isn't kicked up at each edge. Both sides: a mesh's faces may point either way.
                _ => SharedShape::trimesh_with_flags(
                    points.clone(),
                    tris.clone(),
                    rapier3d::parry::shape::TriMeshFlags::FIX_INTERNAL_EDGES_TWO_SIDED,
                )
                .or_else(|_| SharedShape::trimesh(points, tris))
                .ok(),
            };
        }
        // Box, sphere, capsule, cylinder: their sizes, or the mesh's bounds.
        let fit = c.fit_to_mesh && mesh.is_some();
        let (size, offset) = match (fit, &mesh) {
            (true, Some(m)) => (m.max - m.min, (m.max + m.min) * 0.5),
            _ => (c.size, Vec3::ZERO),
        };
        let shape = match c.shape {
            ColliderShape::Box => {
                let h = (size * s * 0.5).max(Vec3::splat(1e-4));
                SharedShape::cuboid(h.x, h.y, h.z)
            }
            ColliderShape::Sphere => {
                let r = if fit {
                    size.max_element() * 0.5
                } else {
                    c.radius
                };
                SharedShape::ball((r * s.max_element()).max(1e-4))
            }
            ColliderShape::Capsule | ColliderShape::Cylinder => {
                let (r, h) = if fit {
                    (size.x.max(size.z) * 0.5, size.y)
                } else {
                    (c.radius, c.height)
                };
                let r = (r * s.x.max(s.z)).max(1e-4);
                let h = (h * s.y).max(1e-4);
                if c.shape == ColliderShape::Capsule {
                    SharedShape::capsule_y((h * 0.5 - r).max(0.0), r)
                } else {
                    SharedShape::cylinder(h * 0.5, r)
                }
            }
            _ => return None,
        };
        if fit && offset.length_squared() > 1e-10 {
            return Some(SharedShape::compound(vec![(
                pose(offset * mirror, Quat::IDENTITY),
                shape,
            )]));
        }
        Some(shape)
    }

    fn make_body(&mut self, e: Entity, kind: BodyKind, (p, r): (Vec3, Quat)) {
        let builder = match kind {
            BodyKind::Rigid(rb) => {
                let b = match rb.body_type {
                    BodyType::Dynamic => RigidBodyBuilder::dynamic(),
                    BodyType::Kinematic => RigidBodyBuilder::kinematic_position_based(),
                    BodyType::Static => RigidBodyBuilder::fixed(),
                };
                b.linear_damping(rb.linear_damping.max(0.0))
                    .angular_damping(rb.angular_damping.max(0.0))
                    .gravity_scale(rb.gravity_scale)
                    .ccd_enabled(rb.continuous)
                    .locked_axes(locks(&rb))
            }
            BodyKind::Character(_) => RigidBodyBuilder::kinematic_position_based(),
            BodyKind::Static => RigidBodyBuilder::fixed(),
        };
        let handle = self.world.insert_body(
            builder
                .pose(pose(p, r))
                .user_data(u128::from(e.to_bits().get()))
                .build(),
        );
        self.bodies.insert(
            e,
            Body {
                handle,
                kind,
                written: (p, r),
                seen: None,
                prev: (p, r),
                curr: (p, r),
                grounded: false,
                flags: [false; 3],
                velocity: Vec3::ZERO,
                capsule: None,
                mass_set: None,
            },
        );
    }

    fn remove_body(&mut self, e: Entity) {
        let Some(body) = self.bodies.remove(&e) else {
            return;
        };
        let attached: Vec<Entity> = self
            .colliders
            .iter()
            .filter(|(_, c)| c.body == e)
            .map(|(x, _)| *x)
            .collect();
        for x in attached {
            if let Some(c) = self.colliders.remove(&x) {
                self.disown(c.handle);
            }
        }
        if let Some((c, ..)) = body.capsule {
            self.disown(c);
        }
        self.forced.remove(&body.handle);
        self.world.remove_body_with_colliders(body.handle, true);
    }

    /// Each terrain with a collider: a heightfield of its data's heights on a static body at
    /// its corner, made again when its data changes or it moves.
    fn sync_terrains(&mut self, scene: &Scene) {
        let mut seen = HashSet::new();
        for e in scene.active_with::<umbara_scene::components::Terrain>() {
            let Some(t) = scene
                .get_ref::<umbara_scene::components::Terrain>(e)
                .filter(|t| t.enabled && t.collider)
                .map(|t| t.data.guid().to_owned())
            else {
                continue;
            };
            let Some((data, version)) = umbara_scene::terrain::get(&t) else {
                continue;
            };
            seen.insert(e);
            let origin = scene.global_matrix(e).w_axis.truncate();
            let layer = scene.layer(e);
            let made = (version, origin.to_array(), layer);
            if self.terrains.get(&e).is_some_and(|x| x.made == made) {
                continue;
            }
            self.remove_terrain(e);
            let Ok(d) = data.read() else {
                continue;
            };
            let r = d.resolution as usize;
            if r < 2 {
                continue;
            }
            // Rows along z, columns along x; column after column.
            let mut heights = Vec::with_capacity(r * r);
            for x in 0..r {
                for z in 0..r {
                    heights.push(d.heights[z * r + x]);
                }
            }
            let shape = SharedShape::heightfield(
                rapier3d::parry::utils::Array2::new(r, r, heights),
                RVec::new(d.size.x, 1.0, d.size.z),
            );
            // The heightfield spans its size about its body: the body at its middle.
            let centre = origin + Vec3::new(d.size.x * 0.5, 0.0, d.size.z * 0.5);
            let body = self
                .world
                .insert_body(RigidBodyBuilder::fixed().translation(rv(centre)).build());
            let material = self.material_of(&Collider::default());
            let collider = ColliderBuilder::new(shape)
                .friction(material.friction.max(0.0))
                .restitution(material.bounciness.clamp(0.0, 1.0))
                .friction_combine_rule(combine(material.friction_combine))
                .restitution_combine_rule(combine(material.bounce_combine))
                .collision_groups(self.groups(layer))
                .active_events(ActiveEvents::COLLISION_EVENTS)
                .active_hooks(HOOKS)
                .active_collision_types(collision_types(false))
                .user_data(u128::from(e.to_bits().get()))
                .build();
            let handle = self.world.insert_collider(collider, Some(body));
            self.owners.insert(handle, e);
            self.terrains.insert(
                e,
                TerrainEntry {
                    body,
                    collider: handle,
                    made,
                },
            );
            self.stale = true;
        }
        let gone: Vec<Entity> = self
            .terrains
            .keys()
            .filter(|e| !seen.contains(e))
            .copied()
            .collect();
        for e in gone {
            self.remove_terrain(e);
        }
    }

    fn remove_terrain(&mut self, e: Entity) {
        if let Some(t) = self.terrains.remove(&e) {
            self.disown(t.collider);
            self.world.remove_body_with_colliders(t.body, true);
        }
    }

    fn remove_collider(&mut self, e: Entity) {
        if let Some(c) = self.colliders.remove(&e) {
            self.disown(c.handle);
            self.world.remove_collider(c.handle);
        }
    }

    fn sync_joints(&mut self, scene: &Scene) {
        let mut seen = HashSet::new();
        for e in scene.active_with::<Joint>() {
            let Some(j) = scene.get::<Joint>(e).filter(|j| j.enabled) else {
                continue;
            };
            let Some(own) = self.bodies.get(&e).map(|b| b.handle) else {
                continue;
            };
            let other = (j.connected != EntityId(0))
                .then(|| scene.entity(j.connected))
                .flatten()
                .filter(|o| self.bodies.contains_key(o));
            seen.insert(e);
            // The motor and when it breaks are set on the joint as it is: changing them
            // doesn't make it again (which would take the bodies' turn now as its rest).
            let made = (shape_of(&j), other);
            // Kept while it's as it was made and still in the world (a body made again, of
            // another kind, takes its joints with it).
            let kept = self.joints.get(&e).is_some_and(|x| {
                x.made == made && self.world.impulse_joints.get(x.handle).is_some()
            });
            if !kept {
                self.remove_joint(e);
                self.make_joint(scene, e, &j, own, other, made);
            }
            if let Some(x) = self.joints.get_mut(&e) {
                x.breaks = (j.break_force.max(0.0), j.break_torque.max(0.0));
            }
            self.drive(e, &j);
        }
        let mut gone: Vec<Entity> = self
            .joints
            .keys()
            .filter(|e| !seen.contains(e))
            .copied()
            .collect();
        gone.sort_by_key(|e| e.to_bits());
        for e in gone {
            self.remove_joint(e);
        }
    }

    fn make_joint(
        &mut self,
        scene: &Scene,
        e: Entity,
        j: &Joint,
        own: RigidBodyHandle,
        other: Option<Entity>,
        made: (Joint, Option<Entity>),
    ) {
        // The anchors are in each entity's space, scaled with it, as its colliders are.
        let (p, r, s) = global(scene, e);
        // Connected to the world: a fixed body where the joint is now.
        let (anchor_body, body2, anchor2) = match other.and_then(|o| self.bodies.get(&o)) {
            Some(b) => {
                let (_, _, s2) = global(scene, other.unwrap_or(e));
                (None, b.handle, j.connected_anchor * s2)
            }
            None => {
                let at = p + r * (j.anchor * s);
                let h = self
                    .world
                    .insert_body(RigidBodyBuilder::fixed().translation(rv(at)).build());
                (Some(h), h, Vec3::ZERO)
            }
        };
        // The bodies keep the way they're turned to each other now: the joint's frame on
        // the second is the first's, turned by the difference.
        let turn = |h: RigidBodyHandle| {
            self.world
                .bodies
                .get(h)
                .map_or(Quat::IDENTITY, |b| gq(b.position().rotation))
        };
        let between = rq((turn(body2).inverse() * turn(own)).normalize());
        let (a1, a2) = (rv(j.anchor * s), rv(anchor2));
        let axis = rv(j.axis.normalize_or(Vec3::X));
        // The solver measures the other body from this one: this one turning (or sliding)
        // forwards is the other going backwards, so the limits are the other way round.
        let limits = [-j.max_limit.max(j.min_limit), -j.min_limit.min(j.max_limit)];
        let mut joint: GenericJoint = match j.kind {
            JointKind::Fixed => FixedJointBuilder::new()
                .local_anchor1(a1)
                .local_anchor2(a2)
                .into(),
            JointKind::Hinge => {
                let mut b = RevoluteJointBuilder::new(axis)
                    .local_anchor1(a1)
                    .local_anchor2(a2);
                if j.use_limits {
                    b = b.limits([limits[0].to_radians(), limits[1].to_radians()]);
                }
                b.into()
            }
            JointKind::Ball => SphericalJointBuilder::new()
                .local_anchor1(a1)
                .local_anchor2(a2)
                .into(),
            JointKind::Slider => {
                let mut b = PrismaticJointBuilder::new(axis)
                    .local_anchor1(a1)
                    .local_anchor2(a2);
                if j.use_limits {
                    b = b.limits(limits);
                }
                b.into()
            }
            JointKind::Spring => SpringJointBuilder::new(
                j.rest_length.max(0.0),
                j.stiffness.max(0.0),
                j.damping.max(0.0),
            )
            .local_anchor1(a1)
            .local_anchor2(a2)
            .into(),
        };
        joint.local_frame2.rotation = between * joint.local_frame2.rotation;
        joint.set_contacts_enabled(j.collide_connected);
        let handle = self.world.insert_impulse_joint(own, body2, joint);
        self.joints.insert(
            e,
            JointEntry {
                handle,
                made,
                anchor: anchor_body,
                bodies: (own, body2),
                breaks: (0.0, 0.0),
            },
        );
    }

    /// A hinge's or slider's motor, set before each step: a motor going to a target runs at
    /// the speed that takes it there (slowing as it gets near), no faster than its speed.
    fn drive(&mut self, e: Entity, j: &Joint) {
        let (axis, unit) = match j.kind {
            JointKind::Hinge => (JointAxis::AngX, std::f32::consts::PI / 180.0),
            JointKind::Slider => (JointAxis::LinX, 1.0),
            _ => return,
        };
        let Some(handle) = self.joints.get(&e).map(|x| x.handle) else {
            return;
        };
        let speed = j.motor_speed * unit;
        let wanted = match j.motor {
            JointMotor::Off => None,
            JointMotor::Speed => Some(speed),
            // Close enough (a thousandth of a radian or a meter) it just holds: the same
            // speed each step, so its bodies may sleep.
            JointMotor::Position => self.joint_coordinate(e).map(|at| {
                let gap = j.motor_target * unit - at;
                if gap.abs() < 1e-3 {
                    0.0
                } else {
                    (gap * SERVO_RATE).clamp(-speed.abs(), speed.abs())
                }
            }),
        };
        let force = j.motor_force.max(0.0);
        let Some(now) = self.world.impulse_joints.get(handle) else {
            return;
        };
        let current = now.data.motor(axis).map(|m| (m.target_vel, m.max_force));
        // Unchanged: left alone, so its bodies may sleep.
        let same = match (wanted, current) {
            (None, None) => true,
            (Some(v), Some((cv, cf))) => (v + cv).abs() < 1e-5 && (force - cf).abs() < 1e-5,
            _ => false,
        };
        if same {
            return;
        }
        let Some(joint) = self.world.impulse_joints.get_mut(handle, true) else {
            return;
        };
        match wanted {
            None => {
                joint.data.motor_axes.remove(axis.into());
                joint.data.motors[axis as usize] = Default::default();
            }
            Some(v) => {
                joint.data.set_motor_velocity(axis, -v, MOTOR_STIFFNESS);
                joint.data.set_motor_max_force(axis, force);
            }
        }
    }

    /// Where a hinge or slider is: its angle (radians) or distance (meters) from where it
    /// was made, the entity's body turned (right-handed) or slid along the axis from the
    /// other (the solver measures the other from it: the other way round).
    fn joint_coordinate(&self, e: Entity) -> Option<f32> {
        let x = self.joints.get(&e)?;
        let j = self.world.impulse_joints.get(x.handle)?;
        let b1 = self.world.bodies.get(x.bodies.0)?;
        let b2 = self.world.bodies.get(x.bodies.1)?;
        let f1 = *b1.position() * j.data.local_frame1;
        let f2 = *b2.position() * j.data.local_frame2;
        match x.made.0.kind {
            JointKind::Hinge => {
                let q = gq(f1.rotation.inverse() * f2.rotation);
                let (qx, qw) = if q.w < 0.0 { (-q.x, -q.w) } else { (q.x, q.w) };
                Some(-2.0 * qx.atan2(qw))
            }
            JointKind::Slider => {
                let d = gv(f2.translation - f1.translation);
                Some(-gq(f1.rotation).inverse().mul_vec3(d).x)
            }
            _ => None,
        }
    }

    /// The entity's Joint: how far its hinge has turned (degrees) or its slider slid (meters)
    /// from where it was made; None without a working hinge or slider.
    pub fn joint_position(&self, e: Entity) -> Option<f32> {
        let x = self.joints.get(&e)?;
        let at = self.joint_coordinate(e)?;
        Some(match x.made.0.kind {
            JointKind::Hinge => at.to_degrees(),
            _ => at,
        })
    }

    /// The force (newtons) and torque (newton-meters) the entity's Joint held its bodies
    /// with in the last step: what keeps them together, its limits and its motor. The
    /// torque is the twist at the joint (a lever held out from it twists it by its weight
    /// times its length).
    pub fn joint_force(&self, e: Entity) -> Option<(f32, f32)> {
        let x = self.joints.get(&e)?;
        let j = self.world.impulse_joints.get(x.handle)?;
        let b1 = self.world.bodies.get(x.bodies.0)?;
        let total = |i: usize| j.impulses[i] + j.data.limits[i].impulse + j.data.motors[i].impulse;
        // The impulses are the last substep's, on the entity's body, in the joint's frame
        // there; the angular ones are what turns the body about its centre (by twice: a
        // quaternion's half angle), so the twist at the joint is that less the force's.
        let p = &self.world.integration_parameters;
        let h = p.dt / p.num_solver_iterations.max(1) as f32;
        let f1 = *b1.position() * j.data.local_frame1;
        let turn = gq(f1.rotation);
        let force = turn * Vec3::new(total(0), total(1), total(2)) / h;
        let about_centre = turn * Vec3::new(total(3), total(4), total(5)) * 0.5 / h;
        let arm = gv(f1.translation) - gv(b1.center_of_mass());
        let torque = about_centre - arm.cross(force);
        Some((force.length(), torque.length()))
    }

    /// Joints asked to break that held harder than that this step: switched off, in the
    /// world and on their entities, and told (`take_broken_joints`).
    fn break_joints(&mut self, scene: &mut Scene) {
        let mut broken: Vec<JointBreak> = self
            .joints
            .iter()
            .filter(|(_, x)| x.breaks.0 > 0.0 || x.breaks.1 > 0.0)
            .filter_map(|(e, x)| {
                let (force, torque) = self.joint_force(*e)?;
                let over = (x.breaks.0 > 0.0 && force > x.breaks.0)
                    || (x.breaks.1 > 0.0 && torque > x.breaks.1);
                over.then_some(JointBreak {
                    entity: *e,
                    force,
                    torque,
                })
            })
            .collect();
        broken.sort_by_key(|b| b.entity.to_bits());
        for b in &broken {
            self.remove_joint(b.entity);
            if let Some(mut j) = scene.get::<Joint>(b.entity) {
                j.enabled = false;
                scene.insert(b.entity, j);
            }
        }
        self.broken.extend(broken);
    }

    /// The joints that broke in the last step.
    pub fn take_broken_joints(&mut self) -> Vec<JointBreak> {
        std::mem::take(&mut self.broken)
    }

    fn remove_joint(&mut self, e: Entity) {
        if let Some(j) = self.joints.remove(&e) {
            self.world.remove_impulse_joint(j.handle);
            if let Some(a) = j.anchor {
                self.world.remove_body(a);
            }
        }
    }

    // ---- Stepping ----

    /// One fixed step of `dt` seconds: the world moves, the scene's moving bodies follow, and
    /// what touches what comes back (each pair seen from both sides).
    pub fn step(&mut self, scene: &mut Scene, dt: f32) -> Vec<Contact> {
        let started = Instant::now();
        self.world.gravity = rv(self.settings.gravity);
        self.world.integration_parameters.dt = dt.max(1e-4);
        self.world.integration_parameters.num_solver_iterations =
            self.settings.solver_iterations.clamp(1, 32) as usize;
        self.before = self
            .world
            .bodies
            .iter()
            .filter(|(_, b)| !b.is_fixed())
            .map(|(h, b)| (h, (gv(b.linvel()), gv(b.angvel()), gv(b.center_of_mass()))))
            .collect();
        self.step_vehicles(dt.max(1e-4));
        self.broken.clear();
        self.world
            .step_with_events(&Ignore(&self.ignored), &self.collector);
        self.break_joints(scene);
        for h in self.forced.drain() {
            if let Some(b) = self.world.bodies.get_mut(h) {
                b.reset_forces(false);
                b.reset_torques(false);
            }
        }
        // Where the moving bodies are now.
        let mut moved: Vec<(Entity, (Vec3, Quat))> = self
            .bodies
            .iter()
            .filter(|(_, b)| matches!(b.kind, BodyKind::Rigid(_)))
            .filter_map(|(e, b)| {
                let rb = self.world.bodies.get(b.handle)?;
                if rb.is_fixed() {
                    return None;
                }
                let p = rb.position();
                Some((*e, (gv(p.translation), gq(p.rotation))))
            })
            .collect();
        parents_first(scene, &mut moved);
        for (e, at) in moved {
            if let Some(b) = self.bodies.get_mut(&e) {
                b.prev = b.curr;
                b.curr = at;
                b.written = at;
            }
            write_global(scene, e, at);
        }
        self.step_cloths(scene, dt.max(1e-4));
        let contacts = self.contacts();
        self.stats.step_time = started.elapsed();
        self.stale = false;
        contacts
    }

    /// The scene may have colliders the world hasn't (entities made or switched on since the
    /// last step): the next query brings them in.
    pub fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Queries see the scene's colliders as they are now, those made since the last step
    /// too (what touches is reported by the next step).
    pub fn ready_queries(&mut self, scene: &Scene) {
        if self.stale {
            self.sync(scene);
            self.world
                .detect_collisions(&Ignore(&self.ignored), &self.collector);
            self.stale = false;
        }
    }

    /// What touches what, from this step's events and the pairs still touching. A pair whose
    /// entity has no collider any more (destroyed, switched off, its collider removed) ends
    /// with an exit: the collider's own events can't name it once it's gone. A collider made
    /// again (a new scale, now a trigger) is back before this runs: its pair goes on if the
    /// new one still touches the other as before, and ends with an exit if not.
    fn contacts(&mut self) -> Vec<Contact> {
        let events = self
            .collector
            .0
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default();
        let mut out = Vec::new();
        let mut entered = HashSet::new();
        let key = |a: Entity, b: Entity, t: bool| {
            if a.to_bits() <= b.to_bits() {
                (a, b, t)
            } else {
                (b, a, t)
            }
        };
        for ev in events {
            let (h1, h2, started) = match ev {
                CollisionEvent::Started(a, b, _) => (a, b, true),
                CollisionEvent::Stopped(a, b, _) => (a, b, false),
            };
            let (Some(a), Some(b)) = (self.owner(h1), self.owner(h2)) else {
                continue;
            };
            let trigger = ev.sensor();
            let k = key(a, b, trigger);
            let (point, normal) = if started {
                self.contact_point(h1, h2)
            } else {
                (Vec3::ZERO, Vec3::ZERO)
            };
            // How hard and how fast, on entering.
            let (impulse, closing) = if started && !trigger {
                (
                    self.impulse(h1, h2),
                    self.velocity_at(h2, point) - self.velocity_at(h1, point),
                )
            } else {
                (0.0, Vec3::ZERO)
            };
            if started {
                for (h, e) in [(h1, a), (h2, b)] {
                    match self.body_entity(h).filter(|&body| body != e) {
                        Some(body) => self.body_of.insert(e, body),
                        None => self.body_of.remove(&e),
                    };
                }
            }
            let phase = if started {
                if !self.touching.insert(k) {
                    continue;
                }
                entered.insert(k);
                ContactPhase::Enter
            } else {
                if !self.touching.remove(&k) {
                    continue;
                }
                ContactPhase::Exit
            };
            out.push(Contact {
                entity: a,
                other: b,
                phase,
                trigger,
                point,
                normal: -normal,
                impulse,
                relative_velocity: closing,
            });
            out.push(Contact {
                entity: b,
                other: a,
                phase,
                trigger,
                point,
                normal,
                impulse,
                relative_velocity: -closing,
            });
        }
        // (Nothing touching, nothing to end: the entities with colliders aren't gathered.)
        let remade = std::mem::take(&mut self.remade);
        let mut live: HashMap<Entity, Vec<ColliderHandle>> = HashMap::new();
        if !self.touching.is_empty() {
            for (&h, &e) in &self.owners {
                live.entry(e).or_default().push(h);
            }
        }
        // Whether any of `a`'s colliders touches any of `b`'s now, as a trigger or not.
        let narrow = &self.world.narrow_phase;
        let touches = |a: &Entity, b: &Entity, trigger: bool| {
            let (Some(ha), Some(hb)) = (live.get(a), live.get(b)) else {
                return false;
            };
            ha.iter().any(|&h1| {
                hb.iter().any(|&h2| {
                    if trigger {
                        narrow.intersection_pair(h1, h2) == Some(true)
                    } else {
                        narrow
                            .contact_pair(h1, h2)
                            .is_some_and(|p| p.has_any_active_contact())
                    }
                })
            })
        };
        // In a set order (not the sets'), so scripts hear them the same way every time.
        let pair = |k: &(Entity, Entity, bool)| (k.0.to_bits(), k.1.to_bits(), k.2);
        // Gone: an entity with no collider left, or one whose collider was made again (a new
        // size, now a trigger) and no longer touches the other as the pair says.
        let mut gone: Vec<(Entity, Entity, bool)> = self
            .touching
            .iter()
            .filter(|(a, b, trigger)| {
                !live.contains_key(a)
                    || !live.contains_key(b)
                    || ((remade.contains(a) || remade.contains(b)) && !touches(a, b, *trigger))
            })
            .copied()
            .collect();
        gone.sort_by_key(pair);
        for k in gone {
            self.touching.remove(&k);
            let (a, b, trigger) = k;
            for (x, y) in [(a, b), (b, a)] {
                out.push(Contact {
                    entity: x,
                    other: y,
                    phase: ContactPhase::Exit,
                    trigger,
                    point: Vec3::ZERO,
                    normal: Vec3::ZERO,
                    impulse: 0.0,
                    relative_velocity: Vec3::ZERO,
                });
            }
        }
        // Still touching: a stay each step.
        let mut stays: Vec<(Entity, Entity, bool)> = self
            .touching
            .iter()
            .filter(|k| !entered.contains(*k))
            .copied()
            .collect();
        stays.sort_by_key(pair);
        for (a, b, trigger) in stays {
            for (x, y) in [(a, b), (b, a)] {
                out.push(Contact {
                    entity: x,
                    other: y,
                    phase: ContactPhase::Stay,
                    trigger,
                    point: Vec3::ZERO,
                    normal: Vec3::ZERO,
                    impulse: 0.0,
                    relative_velocity: Vec3::ZERO,
                });
            }
        }
        // A compound body (colliders on its children): its entity hears what they touch,
        // each pair once however many of its colliders touch it.
        let mut body_level = Vec::new();
        let mut body_entered = HashSet::new();
        for c in out.iter().filter(|c| c.phase != ContactPhase::Stay) {
            let Some(&body) = self.body_of.get(&c.entity) else {
                continue;
            };
            let k = (body, c.other, c.trigger);
            if c.phase == ContactPhase::Enter {
                let n = self.body_touching.entry(k).or_insert(0);
                *n += 1;
                if *n == 1 {
                    body_entered.insert(k);
                    body_level.push(Contact { entity: body, ..*c });
                }
            } else if let Some(n) = self.body_touching.get_mut(&k) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    self.body_touching.remove(&k);
                    body_level.push(Contact { entity: body, ..*c });
                }
            }
        }
        let mut held: Vec<(Entity, Entity, bool)> = self.body_touching.keys().copied().collect();
        held.sort_by_key(pair);
        for (body, other, trigger) in held {
            if body_entered.contains(&(body, other, trigger)) {
                continue;
            }
            body_level.push(Contact {
                entity: body,
                other,
                phase: ContactPhase::Stay,
                trigger,
                point: Vec3::ZERO,
                normal: Vec3::ZERO,
                impulse: 0.0,
                relative_velocity: Vec3::ZERO,
            });
        }
        out.extend(body_level);
        out
    }

    /// The entity of the body collider `h` is part of.
    fn body_entity(&self, h: ColliderHandle) -> Option<Entity> {
        let parent = self.world.colliders.get(h)?.parent()?;
        // The body's entity is in its user data (none for a joint's anchor or a terrain's).
        let e = Entity::from_bits(self.world.bodies.get(parent)?.user_data as u64)?;
        self.bodies
            .get(&e)
            .filter(|b| b.handle == parent)
            .map(|_| e)
    }

    /// How fast collider `h`'s body moved at `p` before the step (still for fixed ones).
    fn velocity_at(&self, h: ColliderHandle, p: Vec3) -> Vec3 {
        let Some(parent) = self.world.colliders.get(h).and_then(|c| c.parent()) else {
            return Vec3::ZERO;
        };
        self.before
            .get(&parent)
            .map_or(Vec3::ZERO, |(lin, ang, com)| *lin + ang.cross(p - *com))
    }

    /// The impulse that pushed two colliders apart this step (newton seconds).
    fn impulse(&self, h1: ColliderHandle, h2: ColliderHandle) -> f32 {
        self.world
            .narrow_phase
            .contact_pair(h1, h2)
            .map_or(0.0, |pair| {
                pair.manifolds()
                    .iter()
                    .flat_map(|m| m.points.iter())
                    .map(|p| p.data.impulse)
                    .sum()
            })
    }

    /// Where two colliders touch, and the normal there (from the first towards the second).
    fn contact_point(&self, h1: ColliderHandle, h2: ColliderHandle) -> (Vec3, Vec3) {
        let Some(pair) = self.world.narrow_phase.contact_pair(h1, h2) else {
            return (Vec3::ZERO, Vec3::ZERO);
        };
        let Some(c1) = self.world.colliders.get(pair.collider1) else {
            return (Vec3::ZERO, Vec3::ZERO);
        };
        for m in pair.manifolds() {
            if let Some(pt) = m.points.first() {
                let n = gv(m.data.normal);
                // The manifold's normal goes from the pair's first collider.
                let n = if pair.collider1 == h1 { n } else { -n };
                return (gv(c1.position().transform_point(pt.local_p1)), n);
            }
        }
        (Vec3::ZERO, Vec3::ZERO)
    }

    /// Between steps: bodies that interpolate are drawn `alpha` (0 to 1) of the way from
    /// the last step's pose to this one's. One moved by something else since it was last
    /// drawn (a script, in a frame with no step) keeps that move: the next step takes it there.
    pub fn interpolate(&mut self, scene: &mut Scene, alpha: f32) {
        let alpha = alpha.clamp(0.0, 1.0);
        let mut list: Vec<(Entity, (Vec3, Quat))> = self
            .bodies
            .iter()
            .filter(|(_, b)| {
                matches!(b.kind, BodyKind::Rigid(rb) if rb.interpolate && rb.body_type == BodyType::Dynamic)
            })
            .filter(|(e, b)| {
                if !scene.contains(**e) {
                    return false;
                }
                let (p, r, _) = global(scene, **e);
                close(b.written, (p, r))
            })
            .map(|(e, b)| {
                (
                    *e,
                    (b.prev.0.lerp(b.curr.0, alpha), b.prev.1.slerp(b.curr.1, alpha)),
                )
            })
            .collect();
        parents_first(scene, &mut list);
        for (e, at) in list {
            if let Some(b) = self.bodies.get_mut(&e) {
                b.written = at;
            }
            write_global(scene, e, at);
        }
        self.pose_cloths(scene, alpha);
    }

    /// Before fixed steps: bodies drawn between steps go back to where the physics has them,
    /// so fixed updates (and the step) measure the real pose, not the drawn one. One moved by
    /// something else since it was drawn keeps that move.
    pub fn unsmooth(&mut self, scene: &mut Scene) {
        let mut list: Vec<(Entity, (Vec3, Quat))> = Vec::new();
        for (e, b) in &self.bodies {
            if !matches!(b.kind, BodyKind::Rigid(rb) if rb.interpolate && rb.body_type == BodyType::Dynamic)
                || b.written == b.curr
                || !scene.contains(*e)
            {
                continue;
            }
            let (p, r, _) = global(scene, *e);
            if close(b.written, (p, r)) {
                list.push((*e, b.curr));
            }
        }
        parents_first(scene, &mut list);
        for (e, at) in list {
            if let Some(b) = self.bodies.get_mut(&e) {
                b.written = at;
            }
            write_global(scene, e, at);
        }
    }

    // ---- Cloth ----

    /// The scene's cloths a step on, after the bodies (they touch them where they are now);
    /// those no longer there (or switched off) are drawn as their meshes again.
    fn step_cloths(&mut self, scene: &mut Scene, dt: f32) {
        let list = scene.active_with::<Cloth>();
        if list.is_empty() && self.cloths.is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        for e in list {
            let Some(c) = scene.get::<Cloth>(e).filter(|c| c.enabled) else {
                continue;
            };
            let MeshFor::Here(mesh) = self.mesh_of(scene, e) else {
                continue;
            };
            let at = scene.global_matrix(e);
            let made = (Arc::as_ptr(&mesh) as usize, c.pins, c.pin_band.to_bits());
            if self.cloths.get(&e).is_none_or(|x| x.made != made) {
                let sim = cloth::ClothSim::new(&mesh, at, c.pins, c.pin_band);
                self.cloths.insert(
                    e,
                    ClothEntry {
                        sim,
                        made,
                        prev: Vec::new(),
                        revision: 0,
                    },
                );
            }
            seen.insert(e);
            let thickness = c.thickness.max(0.0);
            let gravity = self.settings.gravity * c.gravity_scale;
            // What it may touch: the colliders near it on its layers (not its own).
            let mut near = Vec::new();
            if c.collide
                && let Some(entry) = self.cloths.get(&e)
            {
                let (lo, hi) = entry.sim.bounds();
                let reach = (entry.sim.top_speed() + gravity.length() * dt) * dt;
                let aabb = Aabb::new(rv(lo), rv(hi)).loosened(thickness + reach + 0.05);
                let layers = in_mask(c.collision_layers);
                let q = self
                    .world
                    .query_pipeline_with_filter(Self::filter(&layers, false));
                for (h, co) in q.intersect_aabb_conservative(aabb) {
                    if self.owners.get(&h) == Some(&e) {
                        continue;
                    }
                    let bb = co.compute_aabb().loosened(thickness + 1e-3);
                    near.push((co.shared_shape().clone(), *co.position(), bb));
                }
            }
            let mut collide = |p: Vec3| -> Option<(Vec3, Vec3)> {
                let mut hit = None;
                let mut p = p;
                for (shape, pose, bb) in &near {
                    if !bb.contains_local_point(rv(p)) {
                        continue;
                    }
                    let proj = shape.project_point(pose, rv(p), false);
                    let on = gv(proj.point);
                    let d = p - on;
                    let dist = d.length();
                    if (!proj.is_inside && dist >= thickness) || dist < 1e-7 {
                        continue;
                    }
                    let normal = if proj.is_inside { -d / dist } else { d / dist };
                    p = on + normal * thickness;
                    hit = Some((p, normal));
                }
                hit
            };
            let params = cloth::ClothParams {
                stretch: c.stretch,
                bend: c.bend,
                damping: c.damping,
                gravity,
                wind: c.wind,
                turbulence: c.turbulence,
                drag: c.drag,
                thickness,
                friction: c.friction,
                substeps: c.substeps,
            };
            if let Some(entry) = self.cloths.get_mut(&e) {
                entry.prev.clone_from(&entry.sim.x);
                entry.sim.step(dt, at, &params, &mut collide);
            }
        }
        let gone: Vec<Entity> = self
            .cloths
            .keys()
            .filter(|e| !seen.contains(*e))
            .copied()
            .collect();
        for e in gone {
            self.cloths.remove(&e);
            if scene.contains(e) {
                let _ = scene.remove::<ClothPose>(e);
            }
        }
        self.pose_cloths(scene, 1.0);
    }

    /// Each cloth's pose for drawing, `alpha` of the way from its last step to this one, in
    /// its entity's space as it is now.
    fn pose_cloths(&mut self, scene: &mut Scene, alpha: f32) {
        for (e, entry) in &mut self.cloths {
            if !scene.contains(*e) {
                continue;
            }
            let x: Vec<Vec3> = if entry.prev.len() == entry.sim.x.len() {
                entry
                    .prev
                    .iter()
                    .zip(&entry.sim.x)
                    .map(|(a, b)| a.lerp(*b, alpha))
                    .collect()
            } else {
                entry.sim.x.clone()
            };
            let (positions, normals) = entry.sim.pose(&x, scene.global_matrix(*e).inverse());
            entry.revision += 1;
            scene.insert(
                *e,
                ClothPose {
                    positions: Arc::new(positions),
                    normals: Arc::new(normals),
                    revision: entry.revision,
                },
            );
        }
    }

    /// How many cloths physics moves.
    pub fn cloths(&self) -> usize {
        self.cloths.len()
    }

    // ---- Bodies, for scripts ----

    fn body_mut(&mut self, e: Entity) -> Option<&mut rapier3d::prelude::RigidBody> {
        let h = self.bodies.get(&e)?.handle;
        self.world.bodies.get_mut(h)
    }

    /// The triangles of the colliders that don't move (no rigid body, or a static one; not
    /// triggers) on these layers (a bit for each), in the world: terrains' too. What a
    /// navmesh is baked from; `skip` leaves out some entities' colliders.
    pub fn static_triangles(&self, layers: u32, skip: &dyn Fn(Entity) -> bool) -> Vec<[Vec3; 3]> {
        let mut out = Vec::new();
        for (h, c) in self.world.colliders.iter() {
            if c.is_sensor() || !c.is_enabled() {
                continue;
            }
            if c.collision_groups().memberships.bits() & layers == 0 {
                continue;
            }
            let fixed = c
                .parent()
                .and_then(|b| self.world.bodies.get(b))
                .is_none_or(|b| b.body_type() == RigidBodyType::Fixed);
            if !fixed || self.owners.get(&h).is_some_and(|&e| skip(e)) {
                continue;
            }
            shape_triangles(c.shape(), c.position(), &mut out);
        }
        out
    }

    pub fn has_body(&self, e: Entity) -> bool {
        self.bodies.contains_key(&e)
    }

    pub fn velocity(&self, e: Entity) -> Vec3 {
        let Some(b) = self.bodies.get(&e) else {
            return Vec3::ZERO;
        };
        if matches!(b.kind, BodyKind::Character(_)) {
            return b.velocity;
        }
        self.world
            .bodies
            .get(b.handle)
            .map_or(Vec3::ZERO, |rb| gv(rb.linvel()))
    }

    pub fn set_velocity(&mut self, e: Entity, v: Vec3) {
        if let Some(rb) = self.body_mut(e) {
            rb.set_linvel(rv(v), true);
        }
    }

    /// Radians per second around each axis.
    pub fn angular_velocity(&self, e: Entity) -> Vec3 {
        self.bodies
            .get(&e)
            .and_then(|b| self.world.bodies.get(b.handle))
            .map_or(Vec3::ZERO, |rb| gv(rb.angvel()))
    }

    pub fn set_angular_velocity(&mut self, e: Entity, v: Vec3) {
        if let Some(rb) = self.body_mut(e) {
            rb.set_angvel(rv(v), true);
        }
    }

    pub fn mass(&self, e: Entity) -> f32 {
        self.bodies
            .get(&e)
            .and_then(|b| self.world.bodies.get(b.handle))
            .map_or(0.0, |rb| rb.mass())
    }

    /// Where it balances, in its own space: its own centre of mass, or its colliders'.
    pub fn local_center_of_mass(&self, e: Entity) -> Vec3 {
        self.bodies
            .get(&e)
            .and_then(|b| self.world.bodies.get(b.handle))
            .map_or(Vec3::ZERO, |rb| {
                gv(rb.mass_properties().local_mprops.local_com)
            })
    }

    /// Where it balances, in the world.
    pub fn world_center_of_mass(&self, e: Entity) -> Vec3 {
        self.bodies
            .get(&e)
            .and_then(|b| self.world.bodies.get(b.handle))
            .map_or(Vec3::ZERO, |rb| gv(rb.center_of_mass()))
    }

    /// Its rotational inertia about its principal axes (kg·m²).
    pub fn inertia(&self, e: Entity) -> Vec3 {
        self.bodies
            .get(&e)
            .and_then(|b| self.world.bodies.get(b.handle))
            .map_or(Vec3::ZERO, |rb| {
                gv(rb.mass_properties().local_mprops.principal_inertia())
            })
    }

    pub fn add_force(&mut self, e: Entity, f: Vec3, mode: ForceMode) {
        let Some(h) = self.bodies.get(&e).map(|b| b.handle) else {
            return;
        };
        let Some(rb) = self.world.bodies.get_mut(h) else {
            return;
        };
        let m = rb.mass().max(1e-6);
        match mode {
            ForceMode::Force => {
                rb.add_force(rv(f), true);
                self.forced.insert(h);
            }
            ForceMode::Acceleration => {
                rb.add_force(rv(f * m), true);
                self.forced.insert(h);
            }
            ForceMode::Impulse => rb.apply_impulse(rv(f), true),
            ForceMode::VelocityChange => rb.apply_impulse(rv(f * m), true),
        }
    }

    /// Pushes at a point (world space): the body turns as well as moves. Acceleration and
    /// velocity change are scaled by its mass, as with `add_force`: it moves the same,
    /// and turns the same for its shape, whatever it weighs.
    pub fn add_force_at(&mut self, e: Entity, f: Vec3, at: Vec3, mode: ForceMode) {
        let Some(h) = self.bodies.get(&e).map(|b| b.handle) else {
            return;
        };
        let Some(rb) = self.world.bodies.get_mut(h) else {
            return;
        };
        let m = rb.mass().max(1e-6);
        match mode {
            ForceMode::Force => {
                rb.add_force_at_point(rv(f), rv(at), true);
                self.forced.insert(h);
            }
            ForceMode::Acceleration => {
                rb.add_force_at_point(rv(f * m), rv(at), true);
                self.forced.insert(h);
            }
            ForceMode::Impulse => rb.apply_impulse_at_point(rv(f), rv(at), true),
            ForceMode::VelocityChange => rb.apply_impulse_at_point(rv(f * m), rv(at), true),
        }
    }

    /// Turns a body. Acceleration (radians per second²) and velocity change (radians per
    /// second) are scaled by its rotational inertia: it turns the same whatever its mass
    /// and shape.
    pub fn add_torque(&mut self, e: Entity, t: Vec3, mode: ForceMode) {
        let Some(h) = self.bodies.get(&e).map(|b| b.handle) else {
            return;
        };
        let Some(rb) = self.world.bodies.get_mut(h) else {
            return;
        };
        match mode {
            ForceMode::Force => {
                rb.add_torque(rv(t), true);
                self.forced.insert(h);
            }
            ForceMode::Acceleration => {
                let t = inertia_times(rb, t);
                rb.add_torque(rv(t), true);
                self.forced.insert(h);
            }
            ForceMode::Impulse => rb.apply_torque_impulse(rv(t), true),
            ForceMode::VelocityChange => {
                let t = inertia_times(rb, t);
                rb.apply_torque_impulse(rv(t), true);
            }
        }
    }

    /// Kinematic bodies: where to be at the next step (they push what's in the way). Others
    /// are put there at once.
    /// Moves a body to `p`, turned to `r` (either left as it is when not given): a kinematic
    /// one at the next step (pushing what's in the way), another at once. A kinematic body
    /// moved and turned in the same step (`move_position`, then `move_rotation`) does both.
    pub fn move_to(&mut self, e: Entity, p: Option<Vec3>, r: Option<Quat>) {
        if let Some(rb) = self.body_mut(e) {
            // What's not given: where it's going this step already, or where it is.
            let (at, turn) = if rb.is_kinematic() {
                let next = rb.next_position();
                (gv(next.translation), gq(next.rotation))
            } else {
                let now = rb.position();
                (gv(now.translation), gq(now.rotation))
            };
            let to = pose(p.unwrap_or(at), r.unwrap_or(turn));
            if rb.is_kinematic() {
                rb.set_next_kinematic_position(to);
            } else {
                rb.set_position(to, true);
            }
        }
    }

    pub fn is_sleeping(&self, e: Entity) -> bool {
        self.bodies
            .get(&e)
            .and_then(|b| self.world.bodies.get(b.handle))
            .is_some_and(|rb| rb.is_sleeping())
    }

    pub fn sleep(&mut self, e: Entity) {
        if let Some(rb) = self.body_mut(e) {
            rb.sleep();
        }
    }

    pub fn wake_up(&mut self, e: Entity) {
        if let Some(rb) = self.body_mut(e) {
            rb.wake_up(true);
        }
    }

    // ---- Characters ----

    /// Moves a character by `motion` (meters, this frame), sliding along what's in the way,
    /// up steps and slopes within its limits, and down onto the ground. The entity follows.
    pub fn move_character(
        &mut self,
        scene: &mut Scene,
        e: Entity,
        motion: Vec3,
        dt: f32,
    ) -> CharacterMove {
        self.ready_queries(scene);
        let none = CharacterMove::default();
        let Some(body) = self.bodies.get(&e) else {
            return none;
        };
        let (BodyKind::Character(c), Some((capsule, ..))) = (body.kind, body.capsule) else {
            return none;
        };
        let handle = body.handle;
        let Some(collider) = self.world.colliders.get(capsule) else {
            return none;
        };
        let shape = collider.shared_shape().clone();
        // The capsule where the entity is now (it may have moved since the last step).
        let (p, r, s) = global(scene, e);
        let scale = s.abs().max_element().max(1e-3);
        let at = pose(p + c.center * scale, Quat::IDENTITY);
        let kcc = KinematicCharacterController {
            up: RVec::Y,
            offset: CharacterLength::Absolute(c.skin_width.max(0.001)),
            slide: true,
            autostep: (c.step_offset > 0.0).then_some(CharacterAutostep {
                max_height: CharacterLength::Absolute(c.step_offset),
                min_width: CharacterLength::Absolute((c.radius * 0.5).max(0.01)),
                include_dynamic_bodies: false,
            }),
            max_slope_climb_angle: c.slope_limit.clamp(0.0, 89.0).to_radians(),
            min_slope_slide_angle: c.slope_limit.clamp(0.0, 89.0).to_radians(),
            snap_to_ground: (c.snap_to_ground > 0.0)
                .then_some(CharacterLength::Absolute(c.snap_to_ground)),
            ..Default::default()
        };
        // What's under it (a held torch's collider, a sword's) moves with it: never in its way.
        let own: HashSet<u64> = if scene.has_children(e) {
            scene
                .subtree(e)
                .into_iter()
                .map(|d| d.to_bits().get())
                .collect()
        } else {
            HashSet::new()
        };
        let not_ignored = |_: ColliderHandle, c: &rapier3d::prelude::Collider| {
            !own.contains(&(c.user_data as u64)) && !self.ignored_by(e, c)
        };
        let filter = QueryFilter::new()
            .exclude_rigid_body(handle)
            .exclude_sensors()
            .groups(self.groups(scene.layer(e)))
            .predicate(&not_ignored);
        let queries = self.world.query_pipeline_with_filter(filter);
        // Out of what it's inside of, before and after: the controller's casts don't see
        // what they start in (it only pushes out a character that doesn't move), so a
        // character a little into the ground would sink further each frame, and with a long
        // frame go through a thin floor.
        let gap = c.skin_width.max(0.001);
        let before = depenetrate(&queries, &*shape, at, gap);
        let at = RPose::from_translation(rv(before)) * at;
        // Along the ground first, then up or down. In one move, the push down that keeps a
        // character grounded meets the ground at once now and then, and the controller then
        // stops it altogether: a frame without moving, a stutter.
        let flat = Vec3::new(motion.x, 0.0, motion.z);
        let mut step = Vec3::ZERO;
        let mut grounded = false;
        let mut met: Vec<(ColliderHandle, Vec3, Vec3)> = Vec::new();
        for part in [flat, Vec3::Y * motion.y] {
            if part == Vec3::ZERO {
                continue;
            }
            let from = RPose::from_translation(rv(step)) * at;
            let r = kcc.move_shape(dt.max(1e-4), &queries, &*shape, &from, rv(part), |c| {
                // witness1 and normal1 are on what it met, in the world's space.
                let point = gv(c.hit.witness1);
                let n = gv(c.hit.normal1).normalize_or_zero();
                if !met.iter().any(|m| m.0 == c.handle) {
                    met.push((c.handle, point, n));
                }
            });
            step += gv(r.translation);
            grounded = r.grounded;
        }
        let after = depenetrate(
            &queries,
            &*shape,
            RPose::from_translation(rv(step)) * at,
            gap,
        );
        let moved = before + step + after;
        let cos = c.slope_limit.clamp(0.0, 89.0).to_radians().cos().max(0.05);
        let mut result = CharacterMove {
            moved,
            grounded,
            below: grounded,
            ..Default::default()
        };
        for (h, point, normal) in met {
            if normal.y >= cos {
                result.below = true;
            } else if normal.y <= -cos {
                result.above = true;
            } else {
                result.sides = true;
            }
            if let Some(entity) = self.owner(h) {
                result.hits.push(Hit {
                    entity,
                    point,
                    normal,
                    distance: 0.0,
                });
            }
        }
        let target = (p + moved, r);
        if let Some(rb) = self.world.bodies.get_mut(handle) {
            rb.set_next_kinematic_position(pose(target.0, target.1));
        }
        if let Some(b) = self.bodies.get_mut(&e) {
            b.written = target;
            b.prev = target;
            b.curr = target;
            b.grounded = result.grounded;
            b.flags = [result.below, result.above, result.sides];
            b.velocity = moved / dt.max(1e-4);
        }
        write_global(scene, e, target);
        result
    }

    pub fn is_grounded(&self, e: Entity) -> bool {
        self.bodies.get(&e).is_some_and(|b| b.grounded)
    }

    /// What a character touched in its last move: below, above, at its sides.
    pub fn character_flags(&self, e: Entity) -> [bool; 3] {
        self.bodies.get(&e).map(|b| b.flags).unwrap_or_default()
    }

    // ---- Queries ----

    /// A query's filter: colliders on the layers in `mask` (by their layer alone: one whose
    /// layer collides with nothing is still found), triggers too if `triggers`.
    fn filter(
        layers: &impl Fn(ColliderHandle, &rapier3d::prelude::Collider) -> bool,
        triggers: bool,
    ) -> QueryFilter<'_> {
        let f = QueryFilter::new().predicate(layers);
        if triggers { f } else { f.exclude_sensors() }
    }

    /// The nearest thing a ray from `origin` along `dir` meets within `max` meters, among the
    /// layers in `mask` (triggers too if `triggers`).
    pub fn raycast(
        &self,
        origin: Vec3,
        dir: Vec3,
        max: f32,
        mask: u32,
        triggers: bool,
    ) -> Option<Hit> {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }
        let ray = Ray::new(rv(origin), rv(dir));
        let layers = in_mask(mask);
        let q = self
            .world
            .query_pipeline_with_filter(Self::filter(&layers, triggers));
        let (h, hit) = q.cast_ray_and_get_normal(&ray, max.max(0.0), true)?;
        let t = hit.time_of_impact;
        Some(Hit {
            entity: self.owner(h)?,
            point: origin + dir * t,
            normal: gv(hit.normal),
            distance: t,
        })
    }

    /// Many rays at once, each as [`Physics::raycast`] casts it (`origin`, direction, max
    /// distance): their hits in the same order, worked out on the worker threads when there
    /// are many. The world is only read, so the answers are those of one ray at a time.
    pub fn raycast_many(
        &self,
        rays: &[(Vec3, Vec3, f32)],
        mask: u32,
        triggers: bool,
    ) -> Vec<Option<Hit>> {
        umbara_scene::par::map(rays, 64, |&(origin, dir, max)| {
            self.raycast(origin, dir, max, mask, triggers)
        })
    }

    /// Whether a solid collider (not a trigger) on the layers in `mask` stands between `from`
    /// and `to`, leaving out the colliders of the entities `skip` says (those of what's at
    /// either end): what muffles a sound behind a wall.
    pub fn blocked(&self, from: Vec3, to: Vec3, mask: u32, skip: &dyn Fn(Entity) -> bool) -> bool {
        let way = to - from;
        let length = way.length();
        if !length.is_finite() || length < 1e-4 {
            return false;
        }
        match self.raycast(from, way, length, mask, false) {
            None => false,
            Some(hit) if !skip(hit.entity) => true,
            // The nearest is left out: anything else on the way?
            Some(_) => self
                .raycast_all(from, way, length, mask, false)
                .iter()
                .any(|h| !skip(h.entity)),
        }
    }

    /// Everything a ray meets, nearest first.
    pub fn raycast_all(
        &self,
        origin: Vec3,
        dir: Vec3,
        max: f32,
        mask: u32,
        triggers: bool,
    ) -> Vec<Hit> {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO {
            return Vec::new();
        }
        let ray = Ray::new(rv(origin), rv(dir));
        let layers = in_mask(mask);
        let q = self
            .world
            .query_pipeline_with_filter(Self::filter(&layers, triggers));
        let mut out: Vec<Hit> = q
            .intersect_ray(ray, max.max(0.0), true)
            .filter_map(|(h, _, hit)| {
                let t = hit.time_of_impact;
                Some(Hit {
                    entity: self.owner(h)?,
                    point: origin + dir * t,
                    normal: gv(hit.normal),
                    distance: t,
                })
            })
            .collect();
        out.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        out
    }

    /// The first thing a sphere of `radius` meets moving from `origin` along `dir`.
    pub fn spherecast(
        &self,
        origin: Vec3,
        radius: f32,
        dir: Vec3,
        max: f32,
        mask: u32,
        triggers: bool,
    ) -> Option<Hit> {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }
        self.cast(
            QueryShape::Sphere(radius),
            origin,
            Quat::IDENTITY,
            dir,
            max,
            mask,
            triggers,
        )
    }

    /// The first thing a shape meets moving from where it is along `dir`, within `max`
    /// meters. Something it starts inside of is met at once (distance 0).
    #[allow(clippy::too_many_arguments)]
    pub fn cast(
        &self,
        shape: QueryShape,
        at: Vec3,
        rot: Quat,
        dir: Vec3,
        max: f32,
        mask: u32,
        triggers: bool,
    ) -> Option<Hit> {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }
        let (shape, at, rot) = shape.placed(at, rot);
        let layers = in_mask(mask);
        let q = self
            .world
            .query_pipeline_with_filter(Self::filter(&layers, triggers));
        let options = ShapeCastOptions {
            max_time_of_impact: max.max(0.0),
            stop_at_penetration: true,
            ..Default::default()
        };
        let (h, hit) = q.cast_shape(&pose(at, rot), rv(dir), &*shape, options)?;
        let t = hit.time_of_impact;
        // witness1 and normal1 are on the collider met, in the world's space.
        Some(Hit {
            entity: self.owner(h)?,
            point: gv(hit.witness1),
            normal: gv(hit.normal1).normalize_or_zero(),
            distance: t,
        })
    }

    /// The entities whose colliders overlap a shape.
    pub fn overlap_shape(
        &self,
        shape: QueryShape,
        at: Vec3,
        rot: Quat,
        mask: u32,
        triggers: bool,
    ) -> Vec<Entity> {
        let (shape, at, rot) = shape.placed(at, rot);
        self.overlap(&shape, pose(at, rot), mask, triggers)
    }

    /// Whether anything overlaps a shape.
    pub fn check(&self, shape: QueryShape, at: Vec3, rot: Quat, mask: u32, triggers: bool) -> bool {
        let (shape, at, rot) = shape.placed(at, rot);
        let layers = in_mask(mask);
        let q = self
            .world
            .query_pipeline_with_filter(Self::filter(&layers, triggers));
        q.intersect_shape(pose(at, rot), &*shape)
            .any(|(h, _)| self.owners.contains_key(&h))
    }

    /// The entities whose colliders overlap a sphere.
    pub fn overlap_sphere(
        &self,
        center: Vec3,
        radius: f32,
        mask: u32,
        triggers: bool,
    ) -> Vec<Entity> {
        let shape = SharedShape::ball(radius.max(1e-4));
        self.overlap(&shape, pose(center, Quat::IDENTITY), mask, triggers)
    }

    /// The entities whose colliders overlap a box (`half` its half sizes).
    pub fn overlap_box(
        &self,
        center: Vec3,
        half: Vec3,
        rotation: Quat,
        mask: u32,
        triggers: bool,
    ) -> Vec<Entity> {
        let h = half.abs().max(Vec3::splat(1e-4));
        let shape = SharedShape::cuboid(h.x, h.y, h.z);
        self.overlap(&shape, pose(center, rotation), mask, triggers)
    }

    fn overlap(&self, shape: &SharedShape, at: RPose, mask: u32, triggers: bool) -> Vec<Entity> {
        let layers = in_mask(mask);
        let q = self
            .world
            .query_pipeline_with_filter(Self::filter(&layers, triggers));
        let mut out: Vec<Entity> = q
            .intersect_shape(at, &**shape)
            .filter_map(|(h, _)| self.owner(h))
            .collect();
        out.sort_by_key(|e| e.to_bits());
        out.dedup();
        out
    }
}

/// Whether a collider's layer is among a query's.
fn in_mask(mask: u32) -> impl Fn(ColliderHandle, &rapier3d::prelude::Collider) -> bool {
    move |_, c| c.collision_groups().memberships.bits() & mask != 0
}

/// What an Optimized collider on `e` wraps: `e` and the active entities under it on the
/// `layers` (`e` whatever its layer), not those under a body of their own.
pub fn tree_parts(scene: &Scene, e: Entity, layers: u32) -> Vec<Entity> {
    let mut skip: HashSet<Entity> = HashSet::new();
    let mut out = Vec::new();
    for d in scene.subtree(e) {
        if d != e {
            let under_skipped = scene.parent(d).is_some_and(|p| skip.contains(&p));
            if under_skipped || scene.has::<RigidBody>(d) || !scene.active_in_hierarchy(d) {
                skip.insert(d);
                continue;
            }
            if layers & (1u32 << u32::from(scene.layer(d)).min(31)) == 0 {
                continue;
            }
        }
        out.push(d);
    }
    out
}

/// Meshes placed in one space (and scaled): their points and triangles, as one. A part
/// placed mirrored, or a mirroring scale, keeps its triangles facing out.
fn merged(parts: &[(Arc<MeshData>, Mat4)], s: Vec3) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let mut points = Vec::new();
    let mut tris = Vec::new();
    let mirrored = s.x * s.y * s.z < 0.0;
    for (m, at) in parts {
        let base = points.len() as u32;
        points.extend(
            m.positions
                .iter()
                .map(|p| at.transform_point3(Vec3::from_array(*p)) * s),
        );
        let flip = mirrored != (at.determinant() < 0.0);
        tris.extend(m.indices.as_chunks::<3>().0.iter().map(|t| {
            if flip {
                [t[0] + base, t[2] + base, t[1] + base]
            } else {
                [t[0] + base, t[1] + base, t[2] + base]
            }
        }));
    }
    (points, tris)
}

/// A mesh's triangles, wound the other way when a scale mirrors it (an odd number of its
/// axes negative), so they still face out.
fn facing_out(mut tris: Vec<[u32; 3]>, s: Vec3) -> Vec<[u32; 3]> {
    if s.x * s.y * s.z < 0.0 {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    tris
}

/// An Optimized collider's edges, for drawing it: its pieces around the meshes (each placed in
/// the collider's space), at most `max` edges.
pub fn optimized_collider_edges(
    meshes: &[(Arc<MeshData>, Mat4)],
    parts: u32,
    faces: u32,
    max: usize,
) -> Vec<[Vec3; 2]> {
    let (points, tris) = merged(meshes, Vec3::ONE);
    let Some(shape) = optimized::shape(&points, &tris, parts, faces) else {
        return Vec::new();
    };
    edges_of(&optimized::pieces_of(&shape), max)
}

/// Each edge of these triangle meshes once (at most `max`).
fn edges_of(meshes: &[(Vec<Vec3>, Vec<[u32; 3]>)], max: usize) -> Vec<[Vec3; 2]> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (part, (v, tris)) in meshes.iter().enumerate() {
        for t in tris {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                // Each edge once, though two triangles share it.
                if !seen.insert((part, a.min(b), a.max(b))) {
                    continue;
                }
                let (Some(pa), Some(pb)) = (v.get(a as usize), v.get(b as usize)) else {
                    continue;
                };
                out.push([*pa, *pb]);
                if out.len() >= max {
                    return out;
                }
            }
        }
    }
    out
}

/// The edges of a mesh collider's shape, in the mesh's space, for drawing it: the mesh's
/// triangles (`Mesh`), its convex hull, or each part of its convex decomposition. At most
/// `max` edges (the rest left out).
pub fn mesh_collider_edges(shape: ColliderShape, mesh: &MeshData, max: usize) -> Vec<[Vec3; 2]> {
    let points: Vec<RVec> = mesh
        .positions
        .iter()
        .map(|p| rv(Vec3::from_array(*p)))
        .collect();
    let tris: Vec<[u32; 3]> = mesh.indices.as_chunks::<3>().0.to_vec();
    let meshes: Vec<(Vec<Vec3>, Vec<[u32; 3]>)> = match shape {
        ColliderShape::ConvexHull => SharedShape::convex_hull(&points)
            .and_then(|s| s.as_convex_polyhedron().map(|c| c.to_trimesh()))
            .map(|(v, i)| vec![(v.into_iter().map(gv).collect(), i)])
            .unwrap_or_default(),
        ColliderShape::ConvexDecomposition => {
            let s = SharedShape::convex_decomposition(&points, &tris);
            s.as_compound()
                .map(|c| {
                    c.shapes()
                        .iter()
                        .filter_map(|(pose, part)| {
                            let (v, i) = part.as_convex_polyhedron()?.to_trimesh();
                            Some((
                                v.into_iter().map(|p| gv(pose.transform_point(p))).collect(),
                                i,
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
        _ => vec![(points.into_iter().map(gv).collect(), tris)],
    };
    edges_of(&meshes, max)
}

/// A shape's triangles, placed at `at`, added to `out` (round shapes as a few sides).
fn shape_triangles(
    shape: &dyn rapier3d::parry::shape::Shape,
    at: &RPose,
    out: &mut Vec<[Vec3; 3]>,
) {
    use rapier3d::parry::shape::TypedShape;
    let mut add = |verts: &[RVec], idx: &[[u32; 3]], at: &RPose| {
        for t in idx {
            let p = |i: u32| gv(at.transform_point(verts[i as usize]));
            out.push([p(t[0]), p(t[1]), p(t[2])]);
        }
    };
    let (v, i) = match shape.as_typed_shape() {
        TypedShape::Ball(b) => b.to_trimesh(8, 12),
        TypedShape::Cuboid(c) => c.to_trimesh(),
        TypedShape::Capsule(c) => c.to_trimesh(8, 12),
        TypedShape::Cylinder(c) => c.to_trimesh(16),
        TypedShape::Cone(c) => c.to_trimesh(16),
        TypedShape::ConvexPolyhedron(c) => c.to_trimesh(),
        TypedShape::HeightField(h) => h.to_trimesh(),
        TypedShape::Voxels(v) => v.to_trimesh(),
        TypedShape::Triangle(t) => (vec![t.a, t.b, t.c], vec![[0, 1, 2]]),
        TypedShape::TriMesh(m) => (m.vertices().to_vec(), m.indices().to_vec()),
        TypedShape::Compound(c) => {
            for (pose, part) in c.shapes() {
                shape_triangles(&**part, &(*at * *pose), out);
            }
            return;
        }
        TypedShape::RoundCuboid(c) => c.inner_shape.to_trimesh(),
        TypedShape::RoundCylinder(c) => c.inner_shape.to_trimesh(16),
        TypedShape::RoundCone(c) => c.inner_shape.to_trimesh(16),
        TypedShape::RoundConvexPolyhedron(c) => c.inner_shape.to_trimesh(),
        _ => return,
    };
    add(&v, &i, at);
}

/// Whether two colliders were made from the same values (floats compared exactly: any edit
/// makes them again).
fn same_collider(a: &ColliderMade, b: &ColliderMade) -> bool {
    a.0 == b.0
        && close(a.1, b.1)
        && a.2.distance_squared(b.2) < 1e-10
        && a.3 == b.3
        && a.4 == b.4
        && a.5 == b.5
}

/// The locks a rigid body's freeze settings make.
fn locks(rb: &RigidBody) -> LockedAxes {
    let mut l = LockedAxes::empty();
    for (on, axis) in [
        (rb.freeze_position_x, LockedAxes::TRANSLATION_LOCKED_X),
        (rb.freeze_position_y, LockedAxes::TRANSLATION_LOCKED_Y),
        (rb.freeze_position_z, LockedAxes::TRANSLATION_LOCKED_Z),
        (rb.freeze_rotation_x, LockedAxes::ROTATION_LOCKED_X),
        (rb.freeze_rotation_y, LockedAxes::ROTATION_LOCKED_Y),
        (rb.freeze_rotation_z, LockedAxes::ROTATION_LOCKED_Z),
    ] {
        if on {
            l |= axis;
        }
    }
    l
}

/// A rigid body's component values onto its body in the world.
fn apply_rigid(b: &mut rapier3d::prelude::RigidBody, rb: &RigidBody) {
    let kind = match rb.body_type {
        BodyType::Dynamic => RigidBodyType::Dynamic,
        BodyType::Kinematic => RigidBodyType::KinematicPositionBased,
        BodyType::Static => RigidBodyType::Fixed,
    };
    if b.body_type() != kind {
        b.set_body_type(kind, true);
    }
    b.set_linear_damping(rb.linear_damping.max(0.0));
    b.set_angular_damping(rb.angular_damping.max(0.0));
    b.set_gravity_scale(rb.gravity_scale, true);
    b.enable_ccd(rb.continuous);
    b.set_locked_axes(locks(rb), true);
}

/// Poses to write to bodies' entities, parents before their children (then by entity, for
/// a set order): a parent put in place after its child would carry the child off with it.
fn parents_first(scene: &Scene, list: &mut [(Entity, (Vec3, Quat))]) {
    if list.len() < 2 {
        return;
    }
    list.sort_by_key(|(e, _)| e.to_bits());
    let mut order: Vec<Entity> = list.iter().map(|(e, _)| *e).collect();
    scene.sort_in_hierarchy_order(&mut order);
    let place: umbara_scene::EntityMap<usize> =
        order.into_iter().enumerate().map(|(i, e)| (e, i)).collect();
    list.sort_by_key(|(e, _)| place.get(e).copied().unwrap_or(usize::MAX));
}

/// Puts an entity at a global pose, its scale kept, under whatever parent it has (left
/// where it is under a parent scaled to nothing, which no pose of its own can undo).
fn write_global(scene: &mut Scene, e: Entity, (p, r): (Vec3, Quat)) {
    let t = scene.transform(e);
    let parent = scene
        .parent(e)
        .map_or(Mat4::IDENTITY, |pe| scene.global_matrix(pe));
    let global = Mat4::from_rotation_translation(r, p);
    let local = parent.inverse() * global;
    let (_, lr, lp) = local.to_scale_rotation_translation();
    if !lr.is_finite() || !lp.is_finite() {
        return;
    }
    scene.set_transform(
        e,
        Transform {
            position: lp,
            rotation: lr.normalize(),
            scale: t.scale,
        },
    );
}

#[cfg(test)]
mod tests;
