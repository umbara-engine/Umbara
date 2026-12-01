//! Vehicles: a Rigid Body held up by its children's Wheel Colliders. Each wheel's tyre is
//! swept down from where the wheel is; a spring and damper push the body up; the tyre grips
//! by how much it slips (along the way it rolls, and sideways), times the ground's friction;
//! the wheel spins of its own, driven, braked and turned by the ground.

use std::collections::HashMap;

use glam::{Quat, Vec3};
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::prelude::{ColliderHandle, QueryFilter, Ray, RigidBodyHandle, SharedShape};
use umbara_scene::components::PhysicsMaterial;
use umbara_scene::wheel::{AntiRollBar, TyreModel, WheelCollider, load_factor, slip_curve};
use umbara_scene::{Entity, Scene};

use crate::{BodyKind, Physics, global, gv, pose, rv};

/// Steps of each wheel's spin within a physics step (its spin changes faster than the body).
const SPIN_STEPS: usize = 4;

/// A body's wheels as they run.
pub(crate) struct Vehicle {
    layer: u8,
    wheels: Vec<WheelRun>,
    /// Anti-roll bars: the two wheels each joins (their places in `wheels`), its stiffness.
    bars: Vec<(usize, usize, f32)>,
}

struct WheelRun {
    entity: Entity,
    c: WheelCollider,
    /// Where it hangs from, in the body's space.
    attach: Vec3,
    /// How far its spring is pressed (meters).
    compression: f32,
    /// Its spin (radians a second, positive rolling forward) and how far it has turned.
    omega: f32,
    angle: f32,
    /// The slip angle its sideways grip has built up to (degrees; Magic Formula tyres with
    /// a relaxation length).
    alpha: f32,
    state: WheelState,
}

/// What a wheel is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelState {
    pub grounded: bool,
    /// Where its tyre meets the ground, the ground's normal there, and what it is.
    pub point: Vec3,
    pub normal: Vec3,
    pub ground: Option<Entity>,
    /// How far the spring is pressed: 0 hanging free, 1 all the way.
    pub compression: f32,
    /// The load on it (newtons): what its spring pushes.
    pub load: f32,
    /// How much it slips along the way it rolls (its spin against the ground: 0 rolling,
    /// above 0 spinning faster, -1 locked), and sideways (degrees).
    pub forward_slip: f32,
    pub sideways_slip: f32,
    /// Which way it rolls and its side, on the ground.
    pub forward: Vec3,
    pub sideways: Vec3,
    /// Turns a minute (positive rolling forward).
    pub rpm: f32,
    /// The wheel's centre and its rotation (the body's, steered, spun): for its mesh.
    pub position: Vec3,
    pub rotation: Quat,
}

/// A tyre's grip along the way it rolls at spin `omega`, ground speed `vx`.
fn forward_force(c: &WheelCollider, omega: f32, vx: f32, load: f32, surface: f32) -> f32 {
    let r = c.radius.max(0.01);
    let slip = (omega * r - vx) / vx.abs().max(1.0);
    if c.tyre_model == TyreModel::MagicFormula {
        return surface * load * load_factor(c, load) * c.longitudinal.grip(slip);
    }
    c.forward_grip * surface * load * slip_curve(slip, c.forward_slip_peak, c.slide_grip)
}

/// The most a tyre grips along and sideways at `load` (before they're combined).
fn grip_limits(c: &WheelCollider, load: f32, surface: f32) -> (f32, f32) {
    if c.tyre_model == TyreModel::MagicFormula {
        let k = surface * load * load_factor(c, load);
        return (k * c.longitudinal.peak.abs(), k * c.lateral.peak.abs());
    }
    let k = c.forward_grip.max(c.side_grip) * surface * load;
    (k, k)
}

impl Physics {
    /// The wheels under each rigid body (their spin and springs kept while they're the same
    /// wheels), their settings and driving as the components say now.
    pub(crate) fn sync_wheels(&mut self, scene: &Scene) {
        let mut want: HashMap<Entity, Vec<(Entity, WheelCollider, Vec3)>> = HashMap::new();
        for e in scene.active_with::<WheelCollider>() {
            let Some(w) = scene.get::<WheelCollider>(e).filter(|w| w.enabled) else {
                continue;
            };
            let Some(body) = scene.ancestors_and_self(e).skip(1).find(|a| {
                self.bodies
                    .get(a)
                    .is_some_and(|b| matches!(b.kind, BodyKind::Rigid(_)))
            }) else {
                continue;
            };
            let (bp, br, _) = global(scene, body);
            let (wp, _, _) = global(scene, e);
            want.entry(body)
                .or_default()
                .push((e, w, br.inverse() * (wp - bp)));
        }
        self.vehicles.retain(|b, _| want.contains_key(b));
        for (body, wheels) in want {
            let layer = scene.layer(body);
            let v = self.vehicles.entry(body).or_insert_with(|| Vehicle {
                layer,
                wheels: Vec::new(),
                bars: Vec::new(),
            });
            v.layer = layer;
            let same = v.wheels.len() == wheels.len()
                && v.wheels.iter().zip(&wheels).all(|(a, b)| a.entity == b.0);
            if !same {
                v.wheels = wheels
                    .iter()
                    .map(|(e, c, at)| WheelRun {
                        entity: *e,
                        c: *c,
                        attach: *at,
                        compression: 0.0,
                        omega: 0.0,
                        angle: 0.0,
                        alpha: 0.0,
                        state: WheelState::default(),
                    })
                    .collect();
            }
            for (w, (_, c, at)) in v.wheels.iter_mut().zip(&wheels) {
                w.c = *c;
                w.attach = *at;
            }
            // Its anti-roll bars (on it, or on what's under it): the wheels each joins.
            let wheel_at = |id| {
                scene
                    .entity(id)
                    .and_then(|e| v.wheels.iter().position(|w| w.entity == e))
            };
            v.bars = scene
                .active_with::<AntiRollBar>()
                .into_iter()
                .filter(|&e| scene.ancestors_and_self(e).any(|a| a == body))
                .filter_map(|e| scene.get::<AntiRollBar>(e))
                .filter(|b| b.enabled)
                .filter_map(|b| Some((wheel_at(b.left)?, wheel_at(b.right)?, b.stiffness)))
                .collect();
        }
    }

    /// Before a step: each vehicle's wheels find the ground, push their body up and grip.
    pub(crate) fn step_vehicles(&mut self, dt: f32) {
        let mut vehicles = std::mem::take(&mut self.vehicles);
        for (body, v) in &mut vehicles {
            if let Some(handle) = self.bodies.get(body).map(|b| b.handle) {
                self.step_vehicle(*body, handle, v, dt);
            }
        }
        self.vehicles = vehicles;
    }

    #[allow(clippy::too_many_lines)]
    fn step_vehicle(&mut self, body: Entity, handle: RigidBodyHandle, v: &mut Vehicle, dt: f32) {
        let Some(rb) = self.world.bodies.get(handle) else {
            return;
        };
        let at = rb.position();
        let (p, q) = (gv(at.translation), crate::gq(at.rotation));
        let up = q * Vec3::Y;
        let mass = rb.mass().max(1e-3);

        let gravity = self.settings.gravity;
        let base_friction = PhysicsMaterial::default().friction.max(1e-3);
        // Impulses for the body, and for the ground under each wheel when it moves.
        let mut impulses: Vec<(RigidBodyHandle, Vec3, Vec3)> = Vec::new();
        {
            let not_ignored =
                |_: ColliderHandle, c: &rapier3d::prelude::Collider| !self.ignored_by(body, c);
            let filter = QueryFilter::new()
                .exclude_rigid_body(handle)
                .exclude_sensors()
                .groups(self.groups(v.layer))
                .predicate(&not_ignored);
            let queries = self.world.query_pipeline_with_filter(filter);
            // The ground under each wheel.
            let mut hits: Vec<Option<(ColliderHandle, Vec3, Vec3)>> = Vec::new();
            for w in &mut v.wheels {
                let c = w.c;
                let steer = Quat::from_rotation_y(-c.steer_angle.to_radians());
                let wq = q * steer;
                let from = p + q * w.attach;
                let travel = c.suspension_distance.max(0.0);
                let found = if c.width > 0.0 {
                    let shape = SharedShape::cylinder(c.width * 0.5, c.radius.max(0.01));
                    let turned = wq * Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
                    let options = ShapeCastOptions {
                        max_time_of_impact: travel,
                        stop_at_penetration: true,
                        ..Default::default()
                    };
                    // Where it touches, in the tyre's middle across: on flat ground a
                    // cylinder touches all along its bottom, and the cast picks one edge or
                    // the other from step to step; the load pushed there swayed the body from
                    // side to side every step. (Its height stays the edge's: it climbs a kerb
                    // by the edge that meets it.)
                    let axle = wq * Vec3::X;
                    queries
                        .cast_shape(&pose(from, turned), rv(-up), &*shape, options)
                        .map(|(h, hit)| {
                            let toi = hit.time_of_impact;
                            let at = gv(hit.witness1);
                            let centre = from - up * toi;
                            (
                                h,
                                toi,
                                at - axle * axle.dot(at - centre),
                                gv(hit.normal1).normalize_or(up),
                            )
                        })
                } else {
                    let ray = Ray::new(rv(from), rv(-up));
                    queries
                        .cast_ray_and_get_normal(&ray, travel + c.radius, true)
                        .map(|(h, hit)| {
                            let t = hit.time_of_impact;
                            (
                                h,
                                (t - c.radius).max(0.0),
                                from - up * t,
                                gv(hit.normal).normalize_or(up),
                            )
                        })
                };
                let pressed = found.map_or(0.0, |(_, t, _, _)| (travel - t).clamp(0.0, travel));
                let speed = (pressed - w.compression) / dt;
                w.compression = pressed;
                let load = if found.is_some() {
                    (c.spring * pressed + c.damper * speed).max(0.0)
                } else {
                    0.0
                };
                w.state.compression = if travel > 0.0 { pressed / travel } else { 0.0 };
                w.state.load = load;
                w.state.position = from - up * (travel - pressed);
                hits.push(found.map(|(h, _, point, normal)| (h, point, normal)));
            }
            // Anti-roll bars: a wheel pressed more than its pair takes load from it (the body
            // leans less).
            for &(a, b, k) in &v.bars {
                if hits[a].is_some() && hits[b].is_some() && a != b {
                    let moved = k.max(0.0) * (v.wheels[a].compression - v.wheels[b].compression);
                    v.wheels[a].state.load = (v.wheels[a].state.load + moved).max(0.0);
                    v.wheels[b].state.load = (v.wheels[b].state.load - moved).max(0.0);
                }
            }
            let grounded = hits.iter().filter(|h| h.is_some()).count().max(1) as f32;
            // Each wheel's share of the body, for the grip that stops it sliding.
            let share = mass / grounded;
            for (w, hit) in v.wheels.iter_mut().zip(&hits) {
                let c = w.c;
                let r = c.radius.max(0.01);
                let inertia = (0.5 * c.mass.max(0.1) * r * r).max(1e-3);
                let steer = Quat::from_rotation_y(-c.steer_angle.to_radians());
                let wq = q * steer;
                let Some((h, point, n)) = *hit else {
                    // In the air: only its engine and brakes turn it.
                    w.omega += c.motor_torque / inertia * dt;
                    let stop = c.brake_torque.max(0.0) / inertia * dt;
                    w.omega = if w.omega.abs() <= stop {
                        0.0
                    } else {
                        w.omega - stop.copysign(w.omega)
                    };
                    w.state.grounded = false;
                    w.state.ground = None;
                    w.state.forward_slip = 0.0;
                    w.state.sideways_slip = 0.0;
                    w.angle += w.omega * dt;
                    w.state.rpm = w.omega * 60.0 / std::f32::consts::TAU;
                    w.state.rotation = wq * Quat::from_rotation_x(-w.angle);
                    continue;
                };
                let load = w.state.load;
                let fwd = wq * Vec3::NEG_Z;
                let f = (fwd - n * fwd.dot(n)).normalize_or(fwd);
                let side = f.cross(n).normalize_or(wq * Vec3::X);
                // The ground's own motion (a moving platform), and its grip.
                let ground_body = self
                    .world
                    .colliders
                    .get(h)
                    .and_then(|col| col.parent())
                    .filter(|&b| self.world.bodies.get(b).is_some_and(|b| !b.is_fixed()));
                let ground_v = ground_body
                    .and_then(|b| self.world.bodies.get(b))
                    .map_or(Vec3::ZERO, |b| gv(b.velocity_at_point(rv(point))));
                let surface = self
                    .world
                    .colliders
                    .get(h)
                    .map_or(1.0, |col| col.friction() / base_friction);
                // The tyre's forces act at the wheel's centre (above the ground, nearer the
                // body's centre of mass: forces at the ground would roll the body over them).
                let centre = w.state.position;
                let vel = gv(rb.velocity_at_point(rv(centre))) - ground_v;
                let (vx, vy) = (vel.dot(f), vel.dot(side));
                // Sideways: by the angle it slides at, but never more than stops it.
                let alpha = vy.atan2(vx.abs().max(0.5)).to_degrees();
                let curve = if c.tyre_model == TyreModel::MagicFormula {
                    // Its grip builds as it rolls on (its relaxation length).
                    let lag = if c.relaxation_length > 0.0 {
                        ((vx.abs() + 1.0) * dt / c.relaxation_length).min(1.0)
                    } else {
                        1.0
                    };
                    w.alpha += (alpha - w.alpha) * lag;
                    -surface * load * load_factor(&c, load) * c.lateral.grip(w.alpha.to_radians())
                } else {
                    -c.side_grip
                        * surface
                        * load
                        * slip_curve(alpha, c.side_slip_peak, c.slide_grip)
                };
                // (Half the slide stopped a step: forces away from the centre of mass turn
                // the body too, and all of it would overshoot.)
                let stop_y = -0.5 * vy * share / dt - gravity.dot(side) * share;
                let mut fy = if curve.abs() > stop_y.abs() {
                    stop_y.clamp(-curve.abs(), curve.abs())
                } else {
                    curve
                };
                // Along the way it rolls: its spin against the ground, in small steps (and
                // implicitly: the tyre's grip turns it faster than a step).
                let h_step = dt / SPIN_STEPS as f32;
                let mut fx_sum = 0.0;
                for _ in 0..SPIN_STEPS {
                    let fx0 = forward_force(&c, w.omega, vx, load, surface);
                    let d = 1e-3;
                    let k = ((forward_force(&c, w.omega + d, vx, load, surface)
                        - forward_force(&c, w.omega - d, vx, load, surface))
                        / (2.0 * d))
                        .max(0.0);
                    let rolling = c.rolling_resistance * load * r * w.omega.signum();
                    let torque = c.motor_torque - rolling - r * (fx0 - k * w.omega);
                    w.omega =
                        (w.omega + h_step / inertia * torque) / (1.0 + h_step * r * k / inertia);
                    let stop = c.brake_torque.max(0.0) / inertia * h_step;
                    w.omega = if w.omega.abs() <= stop {
                        0.0
                    } else {
                        w.omega - stop.copysign(w.omega)
                    };
                    fx_sum += forward_force(&c, w.omega, vx, load, surface);
                }
                let mut fx = fx_sum / SPIN_STEPS as f32;
                // Braked and nearly still: the tyre holds it (on a slope too).
                // (At the body's centre of mass, by its own speed: a hold away from it would
                // turn the body, and the turning would look like sliding.)
                let mut held = 0.0;
                if c.brake_torque > 0.0 && vx.abs() < 1.0 && c.motor_torque.abs() < 1e-3 {
                    let v_com = (gv(rb.linvel()) - ground_v).dot(f);
                    let hold = -v_com * share / dt - gravity.dot(f) * share;
                    let most = (c.brake_torque / r).min(c.forward_grip * surface * load);
                    held = hold.clamp(-most, most);
                    fx = 0.0;
                    w.omega = 0.0;
                }
                // Both together within what the tyre holds (an ellipse: each direction's most).
                let (lx, ly) = grip_limits(&c, load, surface);
                let used = ((fx / lx.max(1e-3)).powi(2) + (fy / ly.max(1e-3)).powi(2)).sqrt();
                if used > 1.0 {
                    fx /= used;
                    fy /= used;
                }
                let grip = f * fx + side * fy;
                impulses.push((handle, centre, grip * dt));
                if held != 0.0 {
                    impulses.push((handle, gv(rb.center_of_mass()), f * held * dt));
                }
                // The ground pushes back along its normal (its grip is the rest).
                impulses.push((handle, point, n * load * dt));
                if let Some(g) = ground_body {
                    impulses.push((g, point, -(grip + f * held + n * load) * dt));
                }
                w.angle += w.omega * dt;
                w.state.grounded = true;
                w.state.point = point;
                w.state.normal = n;
                w.state.ground = self.owner(h);
                w.state.forward_slip = (w.omega * r - vx) / vx.abs().max(1.0);
                w.state.sideways_slip = alpha;
                w.state.forward = f;
                w.state.sideways = side;
                w.state.rpm = w.omega * 60.0 / std::f32::consts::TAU;
                w.state.rotation = wq * Quat::from_rotation_x(-w.angle);
            }
        }
        // As forces over the step (as gravity is), not impulses at its start: the solver's
        // substeps would move the body by the difference.
        for (b, point, impulse) in impulses {
            if let Some(rb) = self.world.bodies.get_mut(b) {
                rb.add_force_at_point(rv(impulse / dt), rv(point), true);
                self.forced.insert(b);
            }
        }
    }

    /// What wheel `e` is doing (if it's a wheel of a body).
    pub fn wheel_state(&self, e: Entity) -> Option<WheelState> {
        self.vehicles
            .values()
            .flat_map(|v| &v.wheels)
            .find(|w| w.entity == e)
            .map(|w| w.state)
    }

    /// How fast a vehicle goes forward (meters a second; below 0 backwards), if `body` has
    /// wheels.
    pub fn vehicle_speed(&self, body: Entity) -> Option<f32> {
        self.vehicles.get(&body)?;
        let rb = self.world.bodies.get(self.bodies.get(&body)?.handle)?;
        let fwd = crate::gq(rb.position().rotation) * Vec3::NEG_Z;
        Some(gv(rb.linvel()).dot(fwd))
    }
}
