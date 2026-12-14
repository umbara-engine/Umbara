use super::*;
use umbara_scene::components::{Collider, ColliderShape, Transform};

const DT: f32 = 1.0 / 60.0;

/// A static floor (its top at y = 0) and nothing else.
fn floor() -> (Scene, Entity) {
    let mut scene = Scene::new("t");
    let ground = scene.spawn("Ground", None);
    scene.set_transform(ground, Transform::from_position(Vec3::new(0.0, -0.5, 0.0)));
    scene.insert(
        ground,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(20.0, 1.0, 20.0),
            ..Default::default()
        },
    );
    (scene, ground)
}

fn crate_at(scene: &mut Scene, y: f32) -> Entity {
    let e = scene.spawn("Crate", None);
    scene.set_transform(e, Transform::from_position(Vec3::new(0.0, y, 0.0)));
    scene.insert(e, RigidBody::default());
    scene.insert(
        e,
        Collider {
            fit_to_mesh: false,
            ..Default::default()
        },
    );
    e
}

fn run(physics: &mut Physics, scene: &mut Scene, steps: usize) -> Vec<Contact> {
    let mut all = Vec::new();
    for _ in 0..steps {
        physics.sync(scene);
        all.extend(physics.step(scene, DT));
    }
    all
}

#[test]
fn a_crate_falls_and_lands_on_the_floor() {
    let (mut scene, ground) = floor();
    let c = crate_at(&mut scene, 3.0);
    let mut physics = Physics::default();
    let contacts = run(&mut physics, &mut scene, 150);
    let y = scene.transform(c).position.y;
    assert!((y - 0.5).abs() < 0.05, "resting on the floor: {y}");
    assert!(
        contacts.iter().any(|k| k.entity == c
            && k.other == ground
            && k.phase == ContactPhase::Enter
            && !k.trigger),
        "the landing is reported"
    );
    assert!(contacts.iter().any(|k| k.phase == ContactPhase::Stay));
    assert_eq!(physics.stats().bodies, 2);
}

#[test]
fn triggers_report_without_stopping_anything() {
    let mut scene = Scene::new("t");
    let zone = scene.spawn("Zone", None);
    scene.insert(
        zone,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(4.0, 1.0, 4.0),
            is_trigger: true,
            ..Default::default()
        },
    );
    let c = crate_at(&mut scene, 3.0);
    let mut physics = Physics::default();
    let contacts = run(&mut physics, &mut scene, 90);
    assert!(scene.transform(c).position.y < -3.0, "fell through");
    let mine: Vec<ContactPhase> = contacts
        .iter()
        .filter(|k| k.entity == zone && k.trigger && k.phase != ContactPhase::Stay)
        .map(|k| k.phase)
        .collect();
    assert_eq!(mine, [ContactPhase::Enter, ContactPhase::Exit]);
}

#[test]
fn rays_hit_what_their_mask_lets_them() {
    let (mut scene, ground) = floor();
    scene.set_layer(ground, 4);
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 1);
    let from = Vec3::new(1.0, 10.0, 0.0);
    let Some(hit) = physics.raycast(from, Vec3::NEG_Y, 100.0, u32::MAX, false) else {
        unreachable!("the floor is below");
    };
    assert_eq!(hit.entity, ground);
    assert!(
        (hit.distance - 10.0).abs() < 1e-3 && hit.normal.y > 0.99,
        "{hit:?}"
    );
    assert!(
        physics
            .raycast(from, Vec3::NEG_Y, 100.0, !(1 << 4), false)
            .is_none()
    );
    assert!(
        physics
            .raycast(from, Vec3::NEG_Y, 5.0, u32::MAX, false)
            .is_none(),
        "too short"
    );
    assert_eq!(
        physics
            .raycast_all(from, Vec3::NEG_Y, 100.0, u32::MAX, false)
            .len(),
        1
    );
    let Some(s) = physics.spherecast(
        Vec3::new(0.0, 10.0, 0.0),
        0.5,
        Vec3::NEG_Y,
        100.0,
        u32::MAX,
        false,
    ) else {
        unreachable!("the sphere lands on the floor");
    };
    assert!((s.distance - 9.5).abs() < 1e-2, "{s:?}");
    assert_eq!(
        physics.overlap_sphere(Vec3::ZERO, 0.2, u32::MAX, false),
        vec![ground]
    );
    assert!(
        physics
            .overlap_sphere(Vec3::new(0.0, 5.0, 0.0), 0.2, u32::MAX, false)
            .is_empty()
    );
}

#[test]
fn layers_that_dont_collide_pass_through() {
    let (mut scene, ground) = floor();
    let c = crate_at(&mut scene, 2.0);
    scene.set_layer(ground, 4);
    scene.set_layer(c, 3);
    let mut settings = PhysicsSettings::default();
    settings.set_collides(3, 4, false);
    let mut physics = Physics::new(settings);
    run(&mut physics, &mut scene, 90);
    assert!(scene.transform(c).position.y < -2.0);
}

#[test]
fn moving_an_entity_moves_its_body_and_forces_push_it() {
    let (mut scene, _) = floor();
    let c = crate_at(&mut scene, 0.5);
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 10);
    // A script puts it elsewhere: the body goes there too.
    scene.set_transform(c, Transform::from_position(Vec3::new(5.0, 0.5, 0.0)));
    run(&mut physics, &mut scene, 5);
    assert!((scene.transform(c).position.x - 5.0).abs() < 0.01);
    physics.add_force(c, Vec3::new(0.0, 0.0, 10.0), ForceMode::VelocityChange);
    run(&mut physics, &mut scene, 10);
    assert!(scene.transform(c).position.z > 0.5, "pushed along +Z");
    assert!(physics.velocity(c).z > 0.0);
}

#[test]
fn characters_walk_on_the_ground_and_stop_at_walls() {
    let (mut scene, _) = floor();
    let wall = scene.spawn("Wall", None);
    scene.set_transform(wall, Transform::from_position(Vec3::new(3.0, 1.0, 0.0)));
    scene.insert(
        wall,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(1.0, 2.0, 10.0),
            ..Default::default()
        },
    );
    let player = scene.spawn("Player", None);
    scene.set_transform(player, Transform::from_position(Vec3::new(0.0, 0.05, 0.0)));
    scene.insert(player, CharacterController::default());
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 2);
    for _ in 0..120 {
        physics.sync(&scene);
        physics.move_character(&mut scene, player, Vec3::new(0.1, -0.1, 0.0), DT);
        physics.step(&mut scene, DT);
    }
    let p = scene.transform(player).position;
    assert!(p.x > 1.5 && p.x < 2.1, "stopped by the wall: {p}");
    assert!(p.y.abs() < 0.1, "on the ground: {p}");
    assert!(physics.is_grounded(player));
}

#[test]
fn a_hinge_keeps_a_pendulum_on_its_arc() {
    let mut scene = Scene::new("t");
    let bob = crate_at(&mut scene, 0.0);
    scene.set_transform(bob, Transform::from_position(Vec3::new(2.0, 5.0, 0.0)));
    scene.insert(
        bob,
        Joint {
            kind: JointKind::Hinge,
            axis: Vec3::Z,
            anchor: Vec3::new(-2.0, 0.0, 0.0),
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 40);
    let p = scene.transform(bob).position;
    let pivot = Vec3::new(0.0, 5.0, 0.0);
    assert!(p.y < 4.5, "it swings down: {p}");
    assert!(
        ((p - pivot).length() - 2.0).abs() < 0.1,
        "at the arm's length: {p}"
    );
    assert_eq!(physics.stats().joints, 1);
}

#[test]
fn colliders_fit_their_mesh_once_it_is_provided() {
    let (mut scene, _) = floor();
    let c = crate_at(&mut scene, 3.0);
    scene.insert(
        c,
        umbara_scene::components::MeshRenderer::with_mesh("builtin:sphere"),
    );
    scene.insert(
        c,
        Collider {
            shape: ColliderShape::ConvexHull,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    physics.sync(&scene);
    assert_eq!(physics.wanted_meshes(), vec!["builtin:sphere".to_owned()]);
    let Some(sphere) = umbara_assets::mesh::builtin("sphere") else {
        unreachable!()
    };
    physics.provide_mesh("builtin:sphere", sphere);
    run(&mut physics, &mut scene, 150);
    let y = scene.transform(c).position.y;
    assert!(
        (y - 0.5).abs() < 0.08,
        "the unit sphere rests on the floor: {y}"
    );
}

/// Meshes asked for before any step and provided: queries meet the colliders made of them at
/// once, before the first step (a car's wheels on a road that is a mesh).
#[test]
fn mesh_colliders_answer_queries_before_the_first_step() {
    let mut scene = Scene::new("t");
    let road = scene.spawn("Road", None);
    scene.insert(
        road,
        umbara_scene::components::MeshRenderer::with_mesh("builtin:cube"),
    );
    scene.insert(
        road,
        Collider {
            shape: ColliderShape::Mesh,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    physics.ask_meshes(&scene);
    assert_eq!(physics.wanted_meshes(), vec!["builtin:cube".to_owned()]);
    let Some(cube) = umbara_assets::mesh::builtin("cube") else {
        unreachable!()
    };
    physics.provide_mesh("builtin:cube", cube);
    physics.ready_queries(&scene);
    let hit = physics.raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y, 10.0, u32::MAX, false);
    assert!(
        hit.as_ref()
            .is_some_and(|h| h.entity == road && (h.distance - 4.5).abs() < 1e-3),
        "the ray meets the unit cube's top: {hit:?}"
    );
}

/// The highest a crate dropped from 2 m gets after first touching the floor.
fn bounce_height(physics: &mut Physics, scene: &mut Scene, c: Entity) -> f32 {
    let mut landed = false;
    let mut top = f32::MIN;
    for _ in 0..120 {
        physics.sync(scene);
        for k in physics.step(scene, DT) {
            landed |= k.entity == c && k.phase == ContactPhase::Enter;
        }
        if landed {
            top = top.max(scene.transform(c).position.y);
        }
    }
    top
}

#[test]
fn physics_materials_are_assets_colliders_name() {
    use umbara_scene::components::{PhysicsMaterial, PhysicsMaterialRef};
    let bouncy = PhysicsMaterial {
        bounciness: 0.9,
        bounce_combine: CombineMode::Maximum,
        ..Default::default()
    };
    // Without a material: no bounce.
    let (mut scene, _) = floor();
    let c = crate_at(&mut scene, 2.0);
    let mut physics = Physics::default();
    let flat = bounce_height(&mut physics, &mut scene, c);
    assert!(flat < 0.6, "it stays down: {flat}");
    // Naming one: the host is asked for it, and then it bounces.
    let (mut scene, _) = floor();
    let c = crate_at(&mut scene, 2.0);
    scene.insert(
        c,
        Collider {
            fit_to_mesh: false,
            material: PhysicsMaterialRef::new("rubber"),
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    physics.sync(&scene);
    assert_eq!(physics.wanted_materials(), vec!["rubber".to_owned()]);
    physics.provide_material("rubber", bouncy);
    let high = bounce_height(&mut physics, &mut scene, c);
    assert!(high > 1.0, "it bounces back up: {high}");
    // The settings' default material, for colliders that name none.
    let (mut scene, _) = floor();
    let c = crate_at(&mut scene, 2.0);
    let settings = PhysicsSettings {
        default_material: PhysicsMaterialRef::new("rubber"),
        ..Default::default()
    };
    let mut physics = Physics::new(settings);
    physics.provide_material("rubber", bouncy);
    let high = bounce_height(&mut physics, &mut scene, c);
    assert!(high > 1.0, "the default bounces too: {high}");
}

#[test]
fn mesh_colliders_show_their_real_shape() {
    let Some(cube) = umbara_assets::mesh::builtin("cube") else {
        unreachable!()
    };
    // The hull of a cube: 8 corners, 12 triangles, 18 edges.
    let hull = mesh_collider_edges(ColliderShape::ConvexHull, &cube, 1000);
    assert_eq!(hull.len(), 18);
    assert!(
        hull.iter()
            .flatten()
            .all(|p| p.abs().max_element() <= 0.5001)
    );
    // The triangles as they are (faces don't share vertices): 6 faces of 5 edges.
    assert_eq!(
        mesh_collider_edges(ColliderShape::Mesh, &cube, 1000).len(),
        30
    );
    assert_eq!(
        mesh_collider_edges(ColliderShape::Mesh, &cube, 7).len(),
        7,
        "capped"
    );
    assert!(!mesh_collider_edges(ColliderShape::ConvexDecomposition, &cube, 1000).is_empty());
}

/// A static trigger zone and a character walking through it: the zone hears it come in and
/// go out (Rapier skips kinematic-static pairs unless asked).
#[test]
fn characters_walk_into_static_triggers() {
    let (mut scene, _) = floor();
    let zone = scene.spawn("Zone", None);
    scene.set_transform(zone, Transform::from_position(Vec3::new(2.0, 1.0, 0.0)));
    scene.insert(
        zone,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(1.0, 2.0, 4.0),
            is_trigger: true,
            ..Default::default()
        },
    );
    let player = scene.spawn("Player", None);
    scene.set_transform(player, Transform::from_position(Vec3::new(0.0, 0.05, 0.0)));
    scene.insert(player, CharacterController::default());
    let mut physics = Physics::default();
    let mut contacts = run(&mut physics, &mut scene, 2);
    for _ in 0..150 {
        physics.sync(&scene);
        physics.move_character(&mut scene, player, Vec3::new(0.05, -0.1, 0.0), DT);
        contacts.extend(physics.step(&mut scene, DT));
    }
    assert!(scene.transform(player).position.x > 4.0, "walked through");
    let heard: Vec<ContactPhase> = contacts
        .iter()
        .filter(|k| k.entity == zone && k.other == player && k.phase != ContactPhase::Stay)
        .map(|k| k.phase)
        .collect();
    assert_eq!(heard, [ContactPhase::Enter, ContactPhase::Exit]);
    // The floor it walks on stays quiet: no collision events against static ground.
    assert!(!contacts.iter().any(|k| k.entity == player && !k.trigger));
}

/// Something touching an entity that's then destroyed hears it leave, once; no stays with
/// the dead entity follow.
#[test]
fn destroyed_entities_end_their_contacts() {
    let (mut scene, ground) = floor();
    let c = crate_at(&mut scene, 0.6);
    let mut physics = Physics::default();
    let contacts = run(&mut physics, &mut scene, 30);
    assert!(
        contacts
            .iter()
            .any(|k| k.entity == ground && k.other == c && k.phase == ContactPhase::Enter)
    );
    scene.despawn(c);
    let after = run(&mut physics, &mut scene, 5);
    let heard: Vec<ContactPhase> = after
        .iter()
        .filter(|k| k.entity == ground && k.other == c)
        .map(|k| k.phase)
        .collect();
    assert_eq!(heard, [ContactPhase::Exit]);
}

/// A collider made again goes on touching what it still touches, and ends what it no
/// longer does: a floor made a little wider keeps its crate; made a trigger, its solid
/// contact ends and a trigger one begins; a trigger moved away ends its contact.
#[test]
fn colliders_made_again_end_the_contacts_they_no_longer_have() {
    let (mut scene, ground) = floor();
    let c = crate_at(&mut scene, 0.6);
    let zone = scene.spawn("Zone", None);
    scene.insert(
        zone,
        Collider {
            fit_to_mesh: false,
            size: Vec3::splat(4.0),
            is_trigger: true,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 60);
    let heard = |contacts: &[Contact], other: Entity, trigger: bool| -> Vec<ContactPhase> {
        contacts
            .iter()
            .filter(|k| k.entity == c && k.other == other && k.trigger == trigger)
            .map(|k| k.phase)
            .collect()
    };

    // Wider, still under the crate: it goes on.
    let Some(mut wide) = scene.get::<Collider>(ground) else {
        unreachable!("the floor has a collider");
    };
    wide.size = Vec3::new(21.0, 1.0, 21.0);
    scene.insert(ground, wide.clone());
    let after = run(&mut physics, &mut scene, 3);
    assert_eq!(heard(&after, ground, false), [ContactPhase::Stay; 3]);

    // Moved off the crate: the trigger's contact ends, once.
    let Some(mut away) = scene.get::<Collider>(zone) else {
        unreachable!("the zone has a collider");
    };
    away.center = Vec3::new(50.0, 0.0, 0.0);
    scene.insert(zone, away);
    let after = run(&mut physics, &mut scene, 3);
    assert_eq!(heard(&after, zone, true), [ContactPhase::Exit]);

    // A trigger now: the solid contact ends, a trigger one begins and ends as it falls.
    wide.is_trigger = true;
    scene.insert(ground, wide);
    let after = run(&mut physics, &mut scene, 90);
    assert_eq!(heard(&after, ground, false), [ContactPhase::Exit]);
    let trigger: Vec<ContactPhase> = heard(&after, ground, true)
        .into_iter()
        .filter(|p| *p != ContactPhase::Stay)
        .collect();
    assert_eq!(trigger, [ContactPhase::Enter, ContactPhase::Exit]);
    assert!(scene.transform(c).position.y < -2.0, "fell through");
    assert_eq!(physics.stats().contacts, 0);
}

/// A landing says how hard it hit (the impulse) and how fast (the floor coming up at the
/// crate); a compound body's entity hears its colliders' contacts, each pair once.
#[test]
fn contacts_tell_how_hard_and_reach_compound_bodies() {
    let (mut scene, ground) = floor();
    let c = crate_at(&mut scene, 3.0);
    let mut physics = Physics::default();
    let contacts = run(&mut physics, &mut scene, 90);
    let Some(land) = contacts
        .iter()
        .find(|k| k.entity == c && k.other == ground && k.phase == ContactPhase::Enter)
    else {
        unreachable!("it lands");
    };
    assert!(land.impulse > 0.5, "{land:?}");
    assert!(
        land.relative_velocity.y > 3.0,
        "the floor comes up at it: {land:?}"
    );
    let floor_side = contacts
        .iter()
        .find(|k| k.entity == ground && k.phase == ContactPhase::Enter);
    assert!(floor_side.is_some_and(|k| k.relative_velocity.y < -3.0));

    // A cart: a body with a collider on each of two children.
    let (mut scene, ground) = floor();
    let cart = scene.spawn("Cart", None);
    scene.set_transform(cart, Transform::from_position(Vec3::new(0.0, 2.0, 0.0)));
    scene.insert(cart, RigidBody::default());
    let mut wheels = Vec::new();
    for x in [-1.0, 1.0] {
        let w = scene.spawn("Wheel", Some(cart));
        scene.set_transform(w, Transform::from_position(Vec3::new(x, 0.0, 0.0)));
        scene.insert(
            w,
            Collider {
                fit_to_mesh: false,
                size: Vec3::splat(0.5),
                ..Default::default()
            },
        );
        wheels.push(w);
    }
    let mut physics = Physics::default();
    let contacts = run(&mut physics, &mut scene, 90);
    let phases = |e: Entity| -> Vec<ContactPhase> {
        contacts
            .iter()
            .filter(|k| k.entity == e && k.other == ground && k.phase != ContactPhase::Stay)
            .map(|k| k.phase)
            .collect()
    };
    for w in &wheels {
        assert_eq!(phases(*w), [ContactPhase::Enter], "each wheel lands");
    }
    assert_eq!(
        phases(cart),
        [ContactPhase::Enter],
        "the cart hears it once"
    );
    assert!(
        contacts
            .iter()
            .any(|k| k.entity == cart && k.phase == ContactPhase::Stay),
        "and stays"
    );
    // Lifted off: one exit for the cart, when the last wheel leaves.
    scene.set_transform(cart, Transform::from_position(Vec3::new(0.0, 5.0, 0.0)));
    let contacts = run(&mut physics, &mut scene, 2);
    let exits = contacts
        .iter()
        .filter(|k| k.entity == cart && k.phase == ContactPhase::Exit)
        .count();
    assert_eq!(exits, 1);
}

/// A character running about on a thin floor made the same frame, at any frame rate, with
/// the usual push down to keep it grounded: never in it (so it never sinks a little more each
/// frame, nor goes through on a long one), and never held back by it.
#[test]
fn characters_stay_on_a_thin_floor_at_any_frame_rate() {
    for dt in [1.0 / 60.0, 1.0 / 30.0, 0.1] {
        let mut scene = Scene::new("t");
        let ground = scene.spawn("Ground", None);
        scene.set_transform(
            ground,
            Transform {
                scale: Vec3::new(6.0, 1.0, 6.0),
                ..Default::default()
            },
        );
        scene.insert(
            ground,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(10.0, 0.2, 10.0),
                center: Vec3::new(0.0, -0.1, 0.0),
                ..Default::default()
            },
        );
        let player = scene.spawn("Player", None);
        scene.insert(
            player,
            CharacterController {
                height: 1.8,
                radius: 0.32,
                center: Vec3::new(0.0, 0.9, 0.0),
                ..Default::default()
            },
        );
        let mut physics = Physics::default();
        let mut low = f32::MAX;
        let mut travelled = 0.0;
        let mut vy = 0.0f32;
        let steps = (8.0 / dt) as usize;
        for i in 0..steps {
            physics.sync(&scene);
            let t = i as f32 * dt;
            let dir = Vec3::new((t * 1.3).sin(), 0.0, (t * 0.7).cos()).normalize();
            if physics.is_grounded(player) {
                vy = -2.0;
            } else {
                vy -= 9.81 * dt;
            }
            let m = dir * 5.5 * dt + Vec3::Y * vy * dt;
            travelled += physics
                .move_character(&mut scene, player, m, dt)
                .moved
                .length();
            physics.step(&mut scene, dt);
            low = low.min(scene.transform(player).position.y);
        }
        let end = scene.transform(player).position;
        assert!(low > -0.005, "dt {dt}: down to {low}");
        assert!((0.0..0.05).contains(&end.y), "dt {dt}: ends at {end}");
        // 5.5 m/s for 8 s, and the push down.
        assert!(travelled > 40.0, "dt {dt}: only {travelled} m");
    }
}

/// Walking on flat ground with the push down that keeps it grounded, a character moves as
/// far every frame: no frame where it stops (its animation would stutter).
#[test]
fn characters_move_every_frame_on_flat_ground() {
    let (mut scene, _) = floor();
    let player = scene.spawn("Player", None);
    scene.insert(
        player,
        CharacterController {
            height: 1.8,
            radius: 0.32,
            center: Vec3::new(0.0, 0.9, 0.0),
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    let mut vy = 0.0f32;
    // 3 m/s for three seconds: within the floor (10 m to its edge).
    for i in 0..180 {
        physics.sync(&scene);
        vy = if physics.is_grounded(player) {
            -2.0
        } else {
            vy - 9.81 * DT
        };
        let m = Vec3::new(3.0 * DT, vy * DT, 0.0);
        let r = physics.move_character(&mut scene, player, m, DT);
        physics.step(&mut scene, DT);
        let flat = Vec3::new(r.moved.x, 0.0, r.moved.z).length() / DT;
        assert!((flat - 3.0).abs() < 0.05, "frame {i}: {flat} m/s");
    }
}

/// "acceleration" and "velocity_change" move and turn a body the same whatever it weighs,
/// pushed at a point or turned; a torque turns it by just what's asked whatever its shape.
#[test]
fn acceleration_and_velocity_change_are_the_same_whatever_the_mass() {
    // A turned slab, so its axes aren't the world's.
    let body = |mass: f32| -> (Scene, Physics, Entity) {
        let mut scene = Scene::new("t");
        let e = scene.spawn("Body", None);
        scene.set_transform(
            e,
            Transform {
                rotation: Quat::from_rotation_x(0.5),
                ..Transform::from_position(Vec3::new(0.0, 10.0, 0.0))
            },
        );
        scene.insert(
            e,
            RigidBody {
                mass,
                angular_damping: 0.0,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(2.0, 1.0, 0.5),
                ..Default::default()
            },
        );
        let mut physics = Physics::default();
        physics.set_gravity(Vec3::ZERO);
        run(&mut physics, &mut scene, 1);
        (scene, physics, e)
    };
    let near = |a: Vec3, b: Vec3, within: f32| (a - b).length() <= within * b.length();

    // Pushed off its middle, at once: it moves and turns the same, light or heavy.
    let pushed = |mass: f32| {
        let (_, mut physics, e) = body(mass);
        let at = Vec3::new(1.0, 10.0, 0.0);
        physics.add_force_at(e, Vec3::Z, at, ForceMode::VelocityChange);
        (physics.velocity(e), physics.angular_velocity(e))
    };
    let (v_light, w_light) = pushed(1.0);
    let (v_heavy, w_heavy) = pushed(1000.0);
    assert!(near(v_light, Vec3::Z, 1e-3), "{v_light}");
    assert!(near(v_heavy, Vec3::Z, 1e-3), "{v_heavy}");
    assert!(w_light.length() > 0.1, "it turns: {w_light}");
    assert!(near(w_heavy, w_light, 1e-3), "{w_heavy} against {w_light}");

    for mass in [1.0, 1000.0] {
        // Turned at once: just as fast as asked.
        let (_, mut physics, e) = body(mass);
        let spin = Vec3::new(0.0, 2.0, 1.0);
        physics.add_torque(e, spin, ForceMode::VelocityChange);
        let w = physics.angular_velocity(e);
        assert!(near(w, spin, 1e-3), "{mass} kg: {w}");

        // Over a step.
        let (mut scene, mut physics, e) = body(mass);
        let middle = Vec3::new(0.0, 10.0, 0.0);
        physics.add_force_at(e, Vec3::Z * 6.0, middle, ForceMode::Acceleration);
        physics.add_torque(e, Vec3::Y * 3.0, ForceMode::Acceleration);
        run(&mut physics, &mut scene, 1);
        let v = physics.velocity(e);
        let w = physics.angular_velocity(e);
        assert!(near(v, Vec3::Z * 6.0 * DT, 0.02), "{mass} kg: {v}");
        assert!(near(w, Vec3::Y * 3.0 * DT, 0.02), "{mass} kg: {w}");
    }
}

/// A body's own centre of mass and inertia: a push through its middle turns one balanced
/// elsewhere, a torque turns one four times as hard to turn a quarter as fast; set back to
/// its colliders', it's as before.
#[test]
fn bodies_balance_and_turn_as_their_own_mass_says() {
    let spin_after = |rb: RigidBody, push: bool| -> (Vec3, Physics, Entity) {
        let mut scene = Scene::new("t");
        let e = scene.spawn("Body", None);
        scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 10.0, 0.0)));
        scene.insert(e, rb);
        scene.insert(
            e,
            Collider {
                fit_to_mesh: false,
                ..Default::default()
            },
        );
        let mut physics = Physics::default();
        physics.set_gravity(Vec3::ZERO);
        run(&mut physics, &mut scene, 1);
        if push {
            // Through the entity's middle (where the collider's centre is).
            physics.add_force_at(
                e,
                Vec3::new(0.0, 0.0, 10.0),
                Vec3::new(0.0, 10.0, 0.0),
                ForceMode::Impulse,
            );
        } else {
            physics.add_torque(e, Vec3::new(0.0, 1.0, 0.0), ForceMode::Impulse);
        }
        run(&mut physics, &mut scene, 1);
        (physics.angular_velocity(e), physics, e)
    };
    let auto = RigidBody::default();
    let (w, physics, e) = spin_after(auto, true);
    assert!(w.length() < 1e-4, "balanced at its middle: {w}");
    assert!(physics.local_center_of_mass(e).length() < 1e-4);
    let low = RigidBody {
        auto_center_of_mass: false,
        center_of_mass: Vec3::new(0.0, -0.4, 0.0),
        ..Default::default()
    };
    let (w, physics, e) = spin_after(low, true);
    assert!(
        w.x.abs() > 0.1,
        "balanced low, a push at its middle turns it: {w}"
    );
    assert!((physics.local_center_of_mass(e) - Vec3::new(0.0, -0.4, 0.0)).length() < 1e-4);
    assert!((physics.world_center_of_mass(e).y - 9.6).abs() < 0.05);
    assert!(
        (physics.mass(e) - 1.0).abs() < 1e-4,
        "its mass kept: {}",
        physics.mass(e)
    );
    let (w1, _, _) = spin_after(
        RigidBody {
            auto_inertia: false,
            inertia: Vec3::splat(1.0),
            ..Default::default()
        },
        false,
    );
    let (w4, physics, e) = spin_after(
        RigidBody {
            auto_inertia: false,
            inertia: Vec3::splat(4.0),
            ..Default::default()
        },
        false,
    );
    assert!((w1.y / w4.y - 4.0).abs() < 0.05, "{w1} vs {w4}");
    assert!((physics.inertia(e) - Vec3::splat(4.0)).length() < 1e-3);
}

/// Back to its colliders': the colliders weigh again, and it turns as it did.
#[test]
fn bodies_given_back_their_colliders_mass_turn_as_before() {
    let mut scene = Scene::new("t");
    let e = scene.spawn("Body", None);
    scene.insert(
        e,
        RigidBody {
            auto_center_of_mass: false,
            center_of_mass: Vec3::new(0.0, -0.4, 0.0),
            mass: 3.0,
            ..Default::default()
        },
    );
    scene.insert(
        e,
        Collider {
            fit_to_mesh: false,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    physics.set_gravity(Vec3::ZERO);
    run(&mut physics, &mut scene, 1);
    assert!(physics.local_center_of_mass(e).y < -0.3);
    if let Some(mut rb) = scene.get::<RigidBody>(e) {
        rb.auto_center_of_mass = true;
        scene.insert(e, rb);
    }
    run(&mut physics, &mut scene, 1);
    assert!(physics.local_center_of_mass(e).length() < 1e-4);
    assert!((physics.mass(e) - 3.0).abs() < 1e-3, "{}", physics.mass(e));
    // A unit cube of 3 kg: 3 · (1 + 1) / 12 = 0.5 about each axis.
    assert!(
        (physics.inertia(e) - Vec3::splat(0.5)).length() < 1e-3,
        "{}",
        physics.inertia(e)
    );
}

#[test]
fn entities_made_to_ignore_each_other_pass_through() {
    let (mut scene, ground) = floor();
    let c = crate_at(&mut scene, 2.0);
    let other = crate_at(&mut scene, 2.0);
    scene.set_transform(other, Transform::from_position(Vec3::new(5.0, 2.0, 0.0)));
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 2);
    physics.ignore_collision(c, ground, true);
    assert!(physics.is_ignoring(ground, c));
    let contacts = run(&mut physics, &mut scene, 90);
    assert!(
        scene.transform(c).position.y < -3.0,
        "fell through the floor"
    );
    assert!(
        (scene.transform(other).position.y - 0.5).abs() < 0.05,
        "the other crate still lands"
    );
    assert!(
        !contacts.iter().any(|k| k.entity == c && k.other == ground),
        "no contact reported"
    );
    // Characters too.
    let player = scene.spawn("Player", None);
    scene.set_transform(player, Transform::from_position(Vec3::new(-5.0, 0.05, 0.0)));
    scene.insert(player, CharacterController::default());
    run(&mut physics, &mut scene, 1);
    physics.ignore_collision(player, ground, true);
    let m = physics.move_character(&mut scene, player, Vec3::new(0.0, -1.0, 0.0), DT);
    assert!(m.moved.y < -0.9, "{m:?}");
}

#[test]
fn layers_stop_colliding_while_playing() {
    let (mut scene, ground) = floor();
    let c = crate_at(&mut scene, 1.0);
    scene.set_layer(ground, 4);
    scene.set_layer(c, 3);
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 60);
    assert!((scene.transform(c).position.y - 0.5).abs() < 0.05);
    physics.set_layers_collide(3, 4, false);
    assert!(!physics.settings().collides(4, 3));
    run(&mut physics, &mut scene, 90);
    assert!(scene.transform(c).position.y < -3.0, "dropped through");
}

#[test]
fn boxes_and_capsules_are_cast_and_checked() {
    let (mut scene, ground) = floor();
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 1);
    let down = Vec3::NEG_Y;
    let Some(b) = physics.cast(
        QueryShape::Box(Vec3::new(1.0, 0.5, 1.0)),
        Vec3::new(2.0, 5.0, 1.0),
        Quat::IDENTITY,
        down,
        100.0,
        u32::MAX,
        false,
    ) else {
        unreachable!("the box lands on the floor");
    };
    assert_eq!(b.entity, ground);
    assert!((b.distance - 4.5).abs() < 1e-2, "{b:?}");
    assert!(b.normal.y > 0.99, "{b:?}");
    assert!(b.point.y.abs() < 1e-2, "{b:?}");
    // A capsule lying down: its lowest point is its radius below its ends.
    let Some(c) = physics.cast(
        QueryShape::Capsule(Vec3::new(-1.0, 3.0, 0.0), Vec3::new(1.0, 3.0, 0.0), 0.5),
        Vec3::ZERO,
        Quat::IDENTITY,
        down,
        100.0,
        u32::MAX,
        false,
    ) else {
        unreachable!("the capsule lands");
    };
    assert!((c.distance - 2.5).abs() < 1e-2, "{c:?}");
    let Some(s) = physics.spherecast(Vec3::new(3.0, 4.0, 0.0), 1.0, down, 100.0, u32::MAX, false)
    else {
        unreachable!("the sphere lands");
    };
    assert!(
        s.normal.y > 0.99 && (s.point - Vec3::new(3.0, 0.0, 0.0)).length() < 1e-2,
        "{s:?}"
    );
    assert!(physics.check(
        QueryShape::Sphere(0.3),
        Vec3::ZERO,
        Quat::IDENTITY,
        u32::MAX,
        false
    ));
    assert!(!physics.check(
        QueryShape::Box(Vec3::splat(0.4)),
        Vec3::new(0.0, 1.0, 0.0),
        Quat::IDENTITY,
        u32::MAX,
        false
    ));
    // Turned 45 degrees, the box's corner reaches down further.
    assert!(physics.check(
        QueryShape::Box(Vec3::splat(0.4)),
        Vec3::new(0.0, 0.5, 0.0),
        Quat::from_rotation_z(std::f32::consts::FRAC_PI_4),
        u32::MAX,
        false
    ));
    assert_eq!(
        physics.overlap_shape(
            QueryShape::Capsule(Vec3::new(0.0, -0.2, 0.0), Vec3::new(0.0, 2.0, 0.0), 0.3),
            Vec3::ZERO,
            Quat::IDENTITY,
            u32::MAX,
            false
        ),
        vec![ground]
    );
}

#[test]
fn characters_say_what_they_touched_and_where() {
    let (mut scene, ground) = floor();
    let wall = scene.spawn("Wall", None);
    scene.set_transform(wall, Transform::from_position(Vec3::new(3.0, 1.0, 0.0)));
    scene.insert(
        wall,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(1.0, 2.0, 10.0),
            ..Default::default()
        },
    );
    let player = scene.spawn("Player", None);
    scene.set_transform(player, Transform::from_position(Vec3::new(0.0, 0.05, 0.0)));
    scene.insert(player, CharacterController::default());
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 2);
    let mut walls = Vec::new();
    let mut last = CharacterMove::default();
    for _ in 0..120 {
        physics.sync(&scene);
        last = physics.move_character(&mut scene, player, Vec3::new(0.1, -0.1, 0.0), DT);
        walls.extend(last.hits.iter().filter(|h| h.entity == wall).copied());
        physics.step(&mut scene, DT);
    }
    assert!(last.below && last.sides && !last.above, "{last:?}");
    assert_eq!(physics.character_flags(player), [true, false, true]);
    assert!(
        last.hits
            .iter()
            .any(|h| h.entity == ground && h.normal.y > 0.9),
        "{last:?}"
    );
    let Some(w) = walls.last() else {
        unreachable!("the wall was hit");
    };
    assert!(w.normal.x < -0.9 && (w.point.x - 2.5).abs() < 0.05, "{w:?}");
}

#[test]
fn queries_see_colliders_before_the_first_step_and_contacts_still_begin() {
    let (mut scene, ground) = floor();
    let c = crate_at(&mut scene, 0.49);
    let mut physics = Physics::default();
    physics.ready_queries(&scene);
    let Some(hit) = physics.raycast(Vec3::new(5.0, 3.0, 0.0), Vec3::NEG_Y, 10.0, u32::MAX, false)
    else {
        unreachable!("the floor is there before any step");
    };
    assert_eq!(hit.entity, ground);
    // The crate already touched the floor when the queries looked: the step still says it
    // began.
    let contacts = run(&mut physics, &mut scene, 1);
    assert!(
        contacts
            .iter()
            .any(|k| k.entity == c && k.other == ground && k.phase == ContactPhase::Enter),
        "{contacts:?}"
    );
}

/// A car: a body on four wheels, on a floor that goes far.
fn car() -> (Scene, Entity, Vec<Entity>) {
    use umbara_scene::wheel::WheelCollider;
    let mut scene = Scene::new("t");
    let ground = scene.spawn("Ground", None);
    scene.set_transform(ground, Transform::from_position(Vec3::new(0.0, -0.5, 0.0)));
    scene.insert(
        ground,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(400.0, 1.0, 400.0),
            ..Default::default()
        },
    );
    let body = scene.spawn("Car", None);
    scene.set_transform(body, Transform::from_position(Vec3::new(0.0, 1.0, 0.0)));
    scene.insert(
        body,
        RigidBody {
            mass: 1000.0,
            ..Default::default()
        },
    );
    scene.insert(
        body,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(1.8, 0.5, 4.0),
            ..Default::default()
        },
    );
    let mut wheels = Vec::new();
    for (x, z) in [(-0.9, -1.4), (0.9, -1.4), (-0.9, 1.4), (0.9, 1.4)] {
        let w = scene.spawn("Wheel", Some(body));
        scene.set_transform(w, Transform::from_position(Vec3::new(x, -0.2, z)));
        scene.insert(w, WheelCollider::default());
        wheels.push(w);
    }
    (scene, body, wheels)
}

#[test]
fn cars_stand_on_their_wheels_drive_forward_steer_and_brake() {
    use umbara_scene::wheel::WheelCollider;
    let (mut scene, body, wheels) = car();
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 180);
    let y = scene.transform(body).position.y;
    // Held up by the springs: its bottom (0.25 below its centre) off the floor.
    assert!(y > 0.35 && y < 1.0, "on its wheels: {y}");
    let Some(w) = physics.wheel_state(wheels[0]) else {
        unreachable!("a wheel");
    };
    assert!(
        w.grounded && w.compression > 0.0 && w.normal.y > 0.9,
        "{w:?}"
    );
    // Torque on all four: it goes forward (-Z).
    let drive = |scene: &mut Scene, torque: f32, brake: f32, steer: f32| {
        for &e in &wheels {
            let mut c = scene.get::<WheelCollider>(e).unwrap_or_default();
            c.motor_torque = torque;
            c.brake_torque = brake;
            c.steer_angle = if scene.transform(e).position.z < 0.0 {
                steer
            } else {
                0.0
            };
            scene.insert(e, c);
        }
    };
    drive(&mut scene, 400.0, 0.0, 0.0);
    run(&mut physics, &mut scene, 120);
    let p = scene.transform(body).position;
    assert!(p.z < -1.0 && p.x.abs() < 0.5, "forward: {p}");
    let speed = physics.vehicle_speed(body).unwrap_or(0.0);
    assert!(speed > 1.0, "{speed}");
    assert!(physics.wheel_state(wheels[0]).is_some_and(|w| w.rpm > 10.0));
    // Steering right: it turns right (towards +X).
    drive(&mut scene, 400.0, 0.0, 20.0);
    run(&mut physics, &mut scene, 90);
    let turned = scene.transform(body).position;
    assert!(turned.x > p.x + 0.3, "turned right: {p} then {turned}");
    // Brakes: it stops.
    drive(&mut scene, 0.0, 3000.0, 0.0);
    run(&mut physics, &mut scene, 240);
    let slow = physics.vehicle_speed(body).unwrap_or(9.0);
    assert!(slow < 0.3, "braked: {slow}");
}

/// A car standing on wide tyres: each touches the ground in its middle across, and the body
/// stands still (the cast found one edge of a tyre or the other from step to step, and the
/// load pushed there swayed it from side to side every step).
#[test]
fn wide_tyres_touch_in_their_middle_and_stand_still() {
    use umbara_scene::wheel::WheelCollider;
    let (mut scene, body, wheels) = car();
    for &e in &wheels {
        scene.insert(
            e,
            WheelCollider {
                width: 0.3,
                ..WheelCollider::default()
            },
        );
    }
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 240);
    let mut sway = 0.0f32;
    for _ in 0..30 {
        run(&mut physics, &mut scene, 1);
        sway = sway.max(physics.angular_velocity(body).length());
        for &w in &wheels {
            let Some(s) = physics.wheel_state(w) else {
                unreachable!("a wheel");
            };
            let axle = scene
                .global_matrix(body)
                .transform_vector3(Vec3::X)
                .normalize();
            let across = axle.dot(s.point - s.position);
            assert!(
                s.grounded && across.abs() < 0.01,
                "touching {across} m off its middle"
            );
        }
    }
    assert!(sway < 0.01, "standing still: turning at {sway} rad/s");
}

/// Each wheel's torque, brake and steering.
fn drive_wheels(scene: &mut Scene, wheels: &[Entity], torque: f32, brake: f32) {
    use umbara_scene::wheel::WheelCollider;
    for &e in wheels {
        let mut c = scene.get::<WheelCollider>(e).unwrap_or_default();
        c.motor_torque = torque;
        c.brake_torque = brake;
        scene.insert(e, c);
    }
}

#[test]
fn wheels_spin_up_lock_and_hold_the_car_still() {
    let (mut scene, body, wheels) = car();
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 120);
    // More torque than the tyres hold: they spin faster than the ground goes.
    drive_wheels(&mut scene, &wheels, 1500.0, 0.0);
    run(&mut physics, &mut scene, 10);
    let Some(w) = physics.wheel_state(wheels[0]) else {
        unreachable!("a wheel");
    };
    assert!(w.forward_slip > 0.3, "wheelspin: {w:?}");
    // Less: they grip and the car gathers speed.
    drive_wheels(&mut scene, &wheels, 300.0, 0.0);
    run(&mut physics, &mut scene, 80);
    let Some(w) = physics.wheel_state(wheels[0]) else {
        unreachable!("a wheel");
    };
    assert!(w.forward_slip.abs() < 0.1, "rolling: {w:?}");
    let fast = physics.vehicle_speed(body).unwrap_or(0.0);
    assert!(fast > 5.0, "{fast}");
    // Brakes far stronger than the grip: the wheels lock and slide.
    drive_wheels(&mut scene, &wheels, 0.0, 20_000.0);
    run(&mut physics, &mut scene, 3);
    let Some(w) = physics.wheel_state(wheels[0]) else {
        unreachable!("a wheel");
    };
    assert!(w.rpm.abs() < 1.0 && w.forward_slip < -0.9, "locked: {w:?}");
    run(&mut physics, &mut scene, 200);
    let still = scene.transform(body).position;
    run(&mut physics, &mut scene, 100);
    assert!(
        scene.transform(body).position.distance(still) < 0.01,
        "held still"
    );
}

#[test]
fn braked_cars_stay_on_a_slope_and_roll_down_without_brakes() {
    let (mut scene, body, wheels) = car();
    // The ground tilted 12 degrees about X: the car's back (+Z) downhill.
    let Some(ground) = scene.find("Ground") else {
        unreachable!("a ground");
    };
    scene.set_transform(
        ground,
        Transform {
            position: Vec3::new(0.0, -0.5, 0.0),
            rotation: Quat::from_rotation_x(12f32.to_radians()),
            scale: Vec3::ONE,
        },
    );
    drive_wheels(&mut scene, &wheels, 0.0, 1500.0);
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 150);
    let held = scene.transform(body).position;
    run(&mut physics, &mut scene, 150);
    let moved = scene.transform(body).position.distance(held);
    assert!(moved < 0.02, "braked, it stays: moved {moved}");
    drive_wheels(&mut scene, &wheels, 0.0, 0.0);
    run(&mut physics, &mut scene, 150);
    assert!(
        scene.transform(body).position.distance(held) > 1.0,
        "released, it rolls"
    );
}

#[test]
fn slippery_ground_grips_less() {
    use umbara_scene::components::{PhysicsMaterial, PhysicsMaterialRef};
    let speed_on = |friction: f32| {
        let (mut scene, body, wheels) = car();
        let mut physics = Physics::default();
        if friction != 0.6 {
            physics.provide_material(
                "ice",
                PhysicsMaterial {
                    friction,
                    ..Default::default()
                },
            );
            if let Some(g) = scene.find("Ground") {
                let mut c = scene.get::<Collider>(g).unwrap_or_default();
                c.material = PhysicsMaterialRef::new("ice");
                scene.insert(g, c);
            }
        }
        run(&mut physics, &mut scene, 120);
        drive_wheels(&mut scene, &wheels, 2000.0, 0.0);
        run(&mut physics, &mut scene, 50);
        physics.vehicle_speed(body).unwrap_or(0.0)
    };
    let asphalt = speed_on(0.6);
    let ice = speed_on(0.06);
    assert!(ice < asphalt * 0.4, "ice {ice} vs asphalt {asphalt}");
}

#[test]
fn swept_tyres_find_a_kerbs_edge_a_ray_misses() {
    use umbara_scene::wheel::WheelCollider;
    let pressed = |width: f32| {
        let mut scene = Scene::new("t");
        let kerb = scene.spawn("Kerb", None);
        // A kerb 10 cm high whose edge is 5 cm right of the wheel's centre.
        scene.set_transform(kerb, Transform::from_position(Vec3::new(1.05, 0.05, 0.0)));
        scene.insert(
            kerb,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(2.0, 0.1, 2.0),
                ..Default::default()
            },
        );
        let ground = scene.spawn("Ground", None);
        scene.set_transform(ground, Transform::from_position(Vec3::new(0.0, -0.5, 0.0)));
        scene.insert(
            ground,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(20.0, 1.0, 20.0),
                ..Default::default()
            },
        );
        let body = scene.spawn("Cart", None);
        scene.set_transform(body, Transform::from_position(Vec3::new(0.0, 0.6, 0.0)));
        scene.insert(
            body,
            RigidBody {
                body_type: umbara_scene::components::BodyType::Kinematic,
                ..Default::default()
            },
        );
        let w = scene.spawn("Wheel", Some(body));
        scene.insert(
            w,
            WheelCollider {
                width,
                ..Default::default()
            },
        );
        let mut physics = Physics::default();
        run(&mut physics, &mut scene, 2);
        physics.wheel_state(w).map_or(0.0, |s| s.compression)
    };
    let ray = pressed(0.0);
    let swept = pressed(0.25);
    assert!(
        swept > ray + 0.2,
        "the tyre's side on the kerb: {swept} vs {ray}"
    );
}

/// How far a car leans turning hard (its right side's height over its left's, as a sine).
fn lean_in_a_turn(bars: bool, model: umbara_scene::wheel::TyreModel) -> (f32, f32) {
    use umbara_scene::wheel::{AntiRollBar, WheelCollider};
    let (mut scene, body, wheels) = car();
    for &e in &wheels {
        let mut c = scene.get::<WheelCollider>(e).unwrap_or_default();
        c.tyre_model = model;
        scene.insert(e, c);
    }
    if bars {
        // Front (-Z) and rear: on children of the body.
        for (left, right) in [(wheels[0], wheels[1]), (wheels[2], wheels[3])] {
            let bar = scene.spawn("Bar", Some(body));
            scene.insert(
                bar,
                AntiRollBar {
                    left: scene.id(left),
                    right: scene.id(right),
                    stiffness: 60_000.0,
                    ..Default::default()
                },
            );
        }
    }
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 120);
    drive_wheels(&mut scene, &wheels, 500.0, 0.0);
    run(&mut physics, &mut scene, 150);
    for &e in &wheels {
        let mut c = scene.get::<WheelCollider>(e).unwrap_or_default();
        c.motor_torque = 150.0;
        c.steer_angle = if scene.transform(e).position.z < 0.0 {
            15.0
        } else {
            0.0
        };
        scene.insert(e, c);
    }
    let mut most: f32 = 0.0;
    for _ in 0..60 {
        run(&mut physics, &mut scene, 2);
        let right = scene.transform(body).rotation * Vec3::X;
        most = most.max(right.y.abs());
    }
    (most, physics.vehicle_speed(body).unwrap_or(0.0))
}

/// Anti-roll bars between each axle's wheels: the car leans less turning hard.
#[test]
fn anti_roll_bars_keep_turning_cars_flatter() {
    use umbara_scene::wheel::TyreModel;
    let (free, _) = lean_in_a_turn(false, TyreModel::Simple);
    let (barred, _) = lean_in_a_turn(true, TyreModel::Simple);
    assert!(free > 0.005, "it leans without: {free}");
    assert!(barred < free * 0.8, "less with: {free} -> {barred}");
}

/// Magic Formula tyres: the car stands, drives and turns as the simple ones do.
#[test]
fn magic_formula_cars_drive_and_turn() {
    use umbara_scene::wheel::TyreModel;
    let (lean, speed) = lean_in_a_turn(false, TyreModel::MagicFormula);
    assert!(speed > 3.0, "{speed}");
    assert!(lean < 0.2, "on its wheels: {lean}");
}

/// A level of many static colliders (under groups, as levels are) and crates falling on them:
/// where everything ends up (to compare across changes, to the bit) and how long a step takes
/// (`cargo test --release -p umbara_physics measured -- --ignored --nocapture`).
#[test]
#[ignore = "a measurement"]
fn a_level_of_static_colliders_is_measured() {
    let (mut scene, _) = floor();
    let level = scene.spawn("Level", None);
    scene.set_transform(
        level,
        Transform {
            position: Vec3::new(0.5, 0.0, -0.25),
            rotation: Quat::from_rotation_y(0.3),
            scale: Vec3::ONE,
        },
    );
    for g in 0..30 {
        let group = scene.spawn("Group", Some(level));
        scene.set_transform(
            group,
            Transform::from_position(Vec3::new(
                (g % 6) as f32 * 3.0 - 9.0,
                0.0,
                (g / 6) as f32 * 3.0 - 7.5,
            )),
        );
        for i in 0..100 {
            let e = scene.spawn("Rock", Some(group));
            scene.set_transform(
                e,
                Transform {
                    position: Vec3::new(
                        (i % 10) as f32 * 0.3 - 1.5,
                        0.1,
                        (i / 10) as f32 * 0.3 - 1.5,
                    ),
                    rotation: Quat::from_rotation_y(i as f32),
                    scale: Vec3::splat(0.2),
                },
            );
            scene.insert(
                e,
                Collider {
                    fit_to_mesh: false,
                    ..Default::default()
                },
            );
        }
    }
    let crates: Vec<Entity> = (0..40)
        .map(|i| {
            let c = crate_at(&mut scene, 2.0 + i as f32 * 0.7);
            let mut t = scene.transform(c);
            t.position.x = (i % 8) as f32 * 2.0 - 8.0;
            t.position.z = (i / 8) as f32 * 2.0 - 5.0;
            scene.set_transform(c, t);
            c
        })
        .collect();
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 5);
    let steps = 300;
    let (mut sync, mut step) = (0.0, 0.0);
    for _ in 0..steps {
        let t = std::time::Instant::now();
        physics.sync(&scene);
        let u = std::time::Instant::now();
        physics.step(&mut scene, DT);
        sync += (u - t).as_secs_f64();
        step += u.elapsed().as_secs_f64();
    }
    let mut h = 0u64;
    for c in crates {
        for v in scene.transform(c).position.to_array() {
            h = (h ^ u64::from(v.to_bits())).wrapping_mul(0x1000_0000_01b3);
        }
    }
    println!(
        "{} colliders: sync {:.3} ms, step {:.3} ms a step; where the crates are: {h:016x}",
        physics.stats().colliders,
        sync * 1000.0 / f64::from(steps),
        step * 1000.0 / f64::from(steps)
    );
}

/// A road's collider follows its spline: the mesh made along it is made again (under the
/// same name) when the spline changes, and the collider is made again from it.
#[test]
fn road_colliders_follow_their_spline_mesh() {
    use umbara_scene::spline::{SplineMesh, mesh_name};
    let mut scene = Scene::new("t");
    let road = scene.spawn("Road", None);
    scene.insert(road, SplineMesh::default());
    scene.insert(
        road,
        Collider {
            shape: ColliderShape::Mesh,
            ..Default::default()
        },
    );
    let name = mesh_name(scene.id(road));
    // A strip 4 m across, from `z0` to `z1` along Z.
    let strip = |z0: f32, z1: f32| {
        MeshData::new(
            vec![
                [-2.0, 0.0, z0],
                [2.0, 0.0, z0],
                [-2.0, 0.0, z1],
                [2.0, 0.0, z1],
            ],
            None,
            None,
            vec![0, 1, 2, 1, 3, 2],
        )
    };
    let down = |physics: &Physics, z: f32| {
        physics
            .raycast(Vec3::new(0.0, 5.0, z), Vec3::NEG_Y, 10.0, u32::MAX, false)
            .is_some()
    };
    let mut physics = Physics::default();
    physics.sync(&scene);
    assert!(!down(&physics, 5.0), "no mesh made yet");
    umbara_assets::generated::set_mesh(&name, strip(0.0, 10.0));
    physics.sync(&scene);
    assert!(
        down(&physics, 5.0) && !down(&physics, 25.0),
        "on the first strip"
    );
    // The spline moved: its mesh is made again.
    umbara_assets::generated::set_mesh(&name, strip(20.0, 30.0));
    physics.sync(&scene);
    assert!(down(&physics, 25.0), "on the new strip");
    assert!(!down(&physics, 5.0), "not where it was");
    umbara_assets::generated::remove(&name);
}

/// A ball dropped on a terrain lands on its ground (on a hill where there's one), and a ray
/// down finds it.
#[test]
fn balls_land_on_terrains() {
    use umbara_scene::components::{Terrain, TerrainDataRef};
    use umbara_scene::terrain::{self, TerrainData};
    let mut scene = Scene::new("t");
    let ground = scene.spawn("Ground", None);
    scene.insert(
        ground,
        Terrain {
            data: TerrainDataRef::new("physics-terrain"),
            ..Default::default()
        },
    );
    let mut d = TerrainData::new(33, Vec3::new(32.0, 10.0, 32.0), 8);
    // A plateau 4 m high in the middle.
    for z in 12..21 {
        for x in 12..21 {
            d.heights[z * 33 + x] = 4.0;
        }
    }
    terrain::provide("physics-terrain", d);
    let ball = scene.spawn("Ball", None);
    scene.set_transform(ball, Transform::from_position(Vec3::new(16.0, 8.0, 16.0)));
    scene.insert(ball, RigidBody::default());
    scene.insert(
        ball,
        Collider {
            shape: ColliderShape::Sphere,
            radius: 0.5,
            fit_to_mesh: false,
            ..Default::default()
        },
    );
    let mut p = Physics::default();
    run(&mut p, &mut scene, 200);
    let y = scene.global_matrix(ball).w_axis.y;
    assert!((y - 4.5).abs() < 0.1, "on the plateau: {y}");
    let hit = p.raycast(
        Vec3::new(2.0, 20.0, 2.0),
        Vec3::NEG_Y,
        100.0,
        u32::MAX,
        false,
    );
    assert!(hit.is_some_and(|h| h.entity == ground && h.point.y.abs() < 0.01));
}

/// Every mesh given to the physics that it asks for (the built-in ones).
fn provide_builtins(physics: &mut Physics) {
    for r in physics.wanted_meshes() {
        if let Some(m) = umbara_assets::mesh::builtin(r.trim_start_matches("builtin:")) {
            physics.provide_mesh(&r, m);
        }
    }
}

/// An Optimized shell around a sphere: every point of the mesh inside it, its faces touching
/// the mesh along the axes (it rests where the mesh would), and far fewer corners than the
/// mesh's own convex hull.
#[test]
fn optimized_colliders_cover_their_mesh_with_few_faces() {
    let Some(sphere) = umbara_assets::mesh::builtin("sphere") else {
        unreachable!()
    };
    let points: Vec<Vec3> = sphere
        .positions
        .iter()
        .map(|p| Vec3::from_array(*p))
        .collect();
    let tris: Vec<[u32; 3]> = sphere.indices.as_chunks::<3>().0.to_vec();
    let Some(shell) = optimized::shape(&points, &tris, 1, 32) else {
        unreachable!("a shell")
    };
    for p in &points {
        let d = shell.distance_to_local_point(rv(*p), true);
        assert!(d < 1e-4, "{p} is inside it ({d})");
    }
    let Some(poly) = shell.as_convex_polyhedron() else {
        unreachable!("one convex piece")
    };
    let hull = SharedShape::convex_hull(&points.iter().map(|&p| rv(p)).collect::<Vec<_>>());
    let hull_corners = hull.and_then(|h| h.as_convex_polyhedron().map(|c| c.points().len()));
    assert!(
        hull_corners.is_some_and(|n| poly.points().len() * 2 < n),
        "{} corners, the hull {hull_corners:?}",
        poly.points().len()
    );
    let lowest = poly.points().iter().fold(f32::MAX, |m, p| m.min(p.y));
    let highest = poly.points().iter().fold(f32::MIN, |m, p| m.max(p.y));
    let mesh_low = points.iter().fold(f32::MAX, |m, p| m.min(p.y));
    assert!(
        (lowest - mesh_low).abs() < 1e-4,
        "its bottom is the mesh's: {lowest}"
    );
    assert!((highest + mesh_low).abs() < 1e-4, "its top too: {highest}");
}

/// A car: an Optimized collider on its body wraps the meshes under it, but not its wheels
/// (on a layer it leaves out) nor what has a body of its own.
#[test]
fn optimized_colliders_wrap_the_children_on_their_layers() {
    let mut scene = Scene::new("t");
    let car = scene.spawn("Car", None);
    scene.insert(
        car,
        RigidBody {
            body_type: BodyType::Static,
            ..Default::default()
        },
    );
    scene.insert(
        car,
        Collider {
            shape: ColliderShape::Optimized,
            mesh_layers: !(1 << 3),
            ..Default::default()
        },
    );
    let body = scene.spawn("Body", Some(car));
    scene.set_transform(body, Transform::from_position(Vec3::new(0.0, 1.0, 0.0)));
    scene.insert(body, MeshRenderer::with_mesh("builtin:cube"));
    let wheel = scene.spawn("Wheel", Some(car));
    scene.set_transform(wheel, Transform::from_position(Vec3::new(3.0, 1.0, 0.0)));
    scene.insert(wheel, MeshRenderer::with_mesh("builtin:cube"));
    scene.set_layer(wheel, 3);
    let trailer = scene.spawn("Trailer", Some(car));
    scene.set_transform(trailer, Transform::from_position(Vec3::new(-3.0, 1.0, 0.0)));
    scene.insert(trailer, MeshRenderer::with_mesh("builtin:cube"));
    scene.insert(trailer, RigidBody::default());
    assert_eq!(tree_parts(&scene, car, !(1 << 3)), vec![car, body]);
    let mut physics = Physics::default();
    physics.ask_meshes(&scene);
    provide_builtins(&mut physics);
    physics.ready_queries(&scene);
    let down = |physics: &Physics, x: f32| {
        physics
            .raycast(Vec3::new(x, 5.0, 0.0), Vec3::NEG_Y, 10.0, u32::MAX, false)
            .filter(|h| h.entity == car)
            .map(|h| h.point.y)
    };
    assert!(
        down(&physics, 0.0).is_some_and(|y| (y - 1.5).abs() < 1e-3),
        "the body's top"
    );
    assert_eq!(down(&physics, 3.0), None, "the wheel is left out");
    assert_eq!(down(&physics, -3.0), None, "the trailer moves on its own");
}

/// Two blocks apart: one piece spans the gap between them, two follow them.
#[test]
fn optimized_colliders_in_parts_follow_hollows() {
    let shell = |parts: u32| {
        let mut scene = Scene::new("t");
        let e = scene.spawn("Blocks", None);
        scene.insert(
            e,
            Collider {
                shape: ColliderShape::Optimized,
                parts,
                ..Default::default()
            },
        );
        for x in [-1.5f32, 1.5] {
            let b = scene.spawn("Block", Some(e));
            scene.set_transform(b, Transform::from_position(Vec3::new(x, 0.0, 0.0)));
            scene.insert(b, MeshRenderer::with_mesh("builtin:cube"));
        }
        let mut physics = Physics::default();
        physics.ask_meshes(&scene);
        provide_builtins(&mut physics);
        physics.ready_queries(&scene);
        let gap = physics.raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::NEG_Y, 10.0, u32::MAX, false);
        let block = physics.raycast(Vec3::new(1.5, 5.0, 0.0), Vec3::NEG_Y, 10.0, u32::MAX, false);
        (gap.is_some(), block.is_some())
    };
    assert_eq!(shell(1), (true, true), "one piece spans the gap");
    assert_eq!(shell(2), (false, true), "two pieces leave it open");
}

/// A car far from the world's origin (a circuit 900 m out), turned every which way and going at
/// 50 m/s, drawn between steps at 144 frames a second: from frame to frame it's drawn moving
/// by the same amount. Its pose read back from the scene (rounded, single precision) was taken
/// for a move by something else now and then, and put the body there, which restarted its
/// drawing between steps: it jumped by up to a step (a metre).
#[test]
fn bodies_far_out_are_drawn_moving_smoothly() {
    let mut scene = Scene::new("t");
    let car = scene.spawn("Car", None);
    scene.set_transform(
        car,
        Transform {
            position: Vec3::new(912.37, -36.41, 703.19),
            rotation: Quat::from_euler(glam::EulerRot::YXZ, -1.6, 0.031, -0.017),
            scale: Vec3::ONE,
        },
    );
    scene.insert(
        car,
        RigidBody {
            gravity_scale: 0.0,
            angular_damping: 0.0,
            linear_damping: 0.0,
            interpolate: true,
            ..Default::default()
        },
    );
    scene.insert(
        car,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(2.0, 1.0, 4.5),
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    let velocity = Vec3::new(-49.7, 0.4, 3.1);
    physics.sync(&scene);
    physics.set_velocity(car, velocity);
    physics.set_angular_velocity(car, Vec3::new(0.0, 0.05, 0.0));
    // As the runtime runs it: fixed steps of 1/50 s in frames of 1/144 s.
    let (step, frame) = (1.0f32 / 50.0, 1.0f32 / 144.0);
    let mut left = 0.0f32;
    let mut drawn = Vec::new();
    for _ in 0..400 {
        left += frame;
        if left >= step {
            physics.unsmooth(&mut scene);
            while left >= step {
                left -= step;
                physics.sync(&scene);
                physics.step(&mut scene, step);
            }
        }
        physics.interpolate(&mut scene, left / step);
        drawn.push(scene.global_matrix(car).w_axis.truncate());
    }
    let expected = velocity.length() * frame;
    // From the first step on (before it, nothing to draw between).
    for (i, w) in drawn.windows(2).enumerate().skip(8) {
        let moved = w[0].distance(w[1]);
        assert!(
            (moved - expected).abs() < 0.02,
            "frame {i}: drawn {moved:.3} m on, {expected:.3} m expected"
        );
    }
}

/// A body drawn between steps, moved by a script in a frame with no step: the next drawing
/// leaves it where the script put it (not back on the old path), and the next step starts
/// from there, continuous or not.
#[test]
fn bodies_drawn_between_steps_go_where_scripts_put_them() {
    for continuous in [false, true] {
        let (mut scene, _) = floor();
        let c = crate_at(&mut scene, 0.5);
        scene.insert(
            c,
            RigidBody {
                interpolate: true,
                continuous,
                ..Default::default()
            },
        );
        let mut physics = Physics::default();
        run(&mut physics, &mut scene, 10);
        physics.interpolate(&mut scene, 0.3);
        // A frame with no step: the script moves it, then it's drawn again.
        scene.set_transform(c, Transform::from_position(Vec3::new(5.0, 0.5, 0.0)));
        physics.interpolate(&mut scene, 0.6);
        assert!(
            (scene.transform(c).position.x - 5.0).abs() < 1e-4,
            "kept where the script put it ({continuous})"
        );
        physics.unsmooth(&mut scene);
        run(&mut physics, &mut scene, 5);
        physics.interpolate(&mut scene, 0.5);
        let x = scene.transform(c).position.x;
        assert!(
            (x - 5.0).abs() < 0.01,
            "the body is there too ({continuous}): {x}"
        );
    }
}

/// A flat floor of many triangles (and, apart, two tiles side by side): a ball rolled across
/// keeps to it, not kicked up at the edges between triangles.
fn roll_over_mesh(tiles: usize) -> f32 {
    use umbara_assets::mesh::MeshData;
    let mut scene = Scene::new("t");
    let mut physics = Physics::default();
    // A grid of 0.5 m squares, 8 m by 2 m, its top at y = 0, split along x into `tiles`.
    let tile_len = 8.0 / tiles as f32;
    for t in 0..tiles {
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        let n = (tile_len / 0.5) as u32;
        for i in 0..=n {
            for j in 0..=4u32 {
                positions.push([i as f32 * 0.5, 0.0, j as f32 * 0.5 - 1.0]);
            }
        }
        for i in 0..n {
            for j in 0..4u32 {
                let a = i * 5 + j;
                indices.extend([a, a + 1, a + 5, a + 1, a + 6, a + 5]);
            }
        }
        let name = format!("tile{t}");
        let e = scene.spawn(&name, None);
        scene.set_transform(
            e,
            Transform::from_position(Vec3::new(-4.0 + t as f32 * tile_len, 0.0, 0.0)),
        );
        scene.insert(e, umbara_scene::components::MeshRenderer::with_mesh(&name));
        scene.insert(
            e,
            Collider {
                shape: ColliderShape::Mesh,
                ..Default::default()
            },
        );
        physics.provide_mesh(&name, MeshData::new(positions, None, None, indices).into());
    }
    let ball = scene.spawn("Ball", None);
    scene.set_transform(ball, Transform::from_position(Vec3::new(-3.8, 0.084, 0.1)));
    scene.insert(
        ball,
        RigidBody {
            continuous: true,
            interpolate: true,
            ..Default::default()
        },
    );
    scene.insert(
        ball,
        Collider {
            shape: ColliderShape::Sphere,
            fit_to_mesh: false,
            radius: 0.084,
            ..Default::default()
        },
    );
    run(&mut physics, &mut scene, 5);
    physics.add_force(ball, Vec3::new(4.0, 0.0, 0.0), ForceMode::VelocityChange);
    let mut most_up = 0.0_f32;
    for _ in 0..240 {
        run(&mut physics, &mut scene, 1);
        if scene.transform(ball).position.x > 3.5 {
            break;
        }
        most_up = most_up.max(physics.velocity(ball).y);
    }
    let at = scene.transform(ball).position;
    assert!(at.x > 1.0 && at.y > 0.0, "it rolled: {at}");
    most_up
}

#[test]
fn balls_roll_over_mesh_colliders_without_hopping() {
    for tiles in [1, 2] {
        let up = roll_over_mesh(tiles);
        assert!(up < 0.05, "no kick at an edge ({tiles} tiles): {up} m/s");
    }
}

/// A ball rolled at `speed` along a course of tiles 1 m long, a mesh each (a floor 0.8 m wide
/// at its height, with an end face down from it at either end, like a kit's straight piece),
/// laid end to end along x: how fast it ever went up, and where it ended.
fn roll_along_tiles(heights: &[f32], speed: f32, continuous: bool) -> (f32, Vec3) {
    use umbara_assets::mesh::MeshData;
    let mut scene = Scene::new("t");
    let mut physics = Physics::default();
    let (w, cap) = (0.4, 0.0633);
    let positions = vec![
        // The floor.
        [-0.5, 0.0, -w],
        [0.5, 0.0, -w],
        [0.5, 0.0, w],
        [-0.5, 0.0, w],
        // Its ends, down from it.
        [-0.5, -cap, -w],
        [-0.5, -cap, w],
        [0.5, -cap, -w],
        [0.5, -cap, w],
    ];
    let indices = vec![0, 2, 1, 0, 3, 2, 0, 4, 5, 0, 5, 3, 1, 2, 7, 1, 7, 6];
    physics.provide_mesh("tile", MeshData::new(positions, None, None, indices).into());
    for (t, &h) in heights.iter().enumerate() {
        let e = scene.spawn("tile", None);
        scene.set_transform(e, Transform::from_position(Vec3::new(t as f32, h, 0.0)));
        scene.insert(e, umbara_scene::components::MeshRenderer::with_mesh("tile"));
        scene.insert(
            e,
            Collider {
                shape: ColliderShape::Mesh,
                ..Default::default()
            },
        );
    }
    let radius = 0.084;
    let ball = scene.spawn("Ball", None);
    scene.set_transform(
        ball,
        Transform::from_position(Vec3::new(-0.3, heights[0] + radius, 0.1)),
    );
    scene.insert(
        ball,
        RigidBody {
            continuous,
            interpolate: true,
            ..Default::default()
        },
    );
    scene.insert(
        ball,
        Collider {
            shape: ColliderShape::Sphere,
            fit_to_mesh: false,
            radius,
            ..Default::default()
        },
    );
    run(&mut physics, &mut scene, 30);
    physics.add_force(ball, Vec3::new(speed, 0.0, 0.0), ForceMode::VelocityChange);
    let mut most_up = 0.0_f32;
    for _ in 0..180 {
        run(&mut physics, &mut scene, 1);
        most_up = most_up.max(physics.velocity(ball).y);
    }
    (most_up, scene.transform(ball).position)
}

#[test]
fn balls_roll_across_the_seams_between_mesh_tiles() {
    for continuous in [false, true] {
        // Level tiles: on over each seam, never kicked up, and off the end.
        let (up, at) = roll_along_tiles(&[0.0; 5], 4.0, continuous);
        assert!(
            up < 0.05,
            "no kick at a seam: {up} m/s (continuous {continuous})"
        );
        assert!(at.x > 4.5 && at.y < -1.0, "it rolled off the end: {at}");
        // A step up is no seam: it stops the ball.
        let (_, at) = roll_along_tiles(&[0.0, 0.04], 0.5, continuous);
        assert!(at.x < 0.5 && at.y < 0.1, "stopped by the step: {at}");
        // A step down is rolled off, not along.
        let (_, at) = roll_along_tiles(&[0.0, -0.04], 1.0, continuous);
        assert!(at.x > 1.0 && at.y < 0.05, "down the step: {at}");
    }
}

/// A kinematic body moved and turned in the same step (a script's `move_position`, then
/// `move_rotation`) does both; one moved alone keeps its turn.
#[test]
fn kinematic_bodies_moved_and_turned_in_a_step_do_both() {
    let mut scene = Scene::new("t");
    let mut physics = Physics::default();
    let lift = scene.spawn("Lift", None);
    scene.set_transform(lift, Transform::from_position(Vec3::new(0.0, -5.0, 0.0)));
    scene.insert(
        lift,
        RigidBody {
            body_type: umbara_scene::components::BodyType::Kinematic,
            ..Default::default()
        },
    );
    scene.insert(lift, Collider::default());
    run(&mut physics, &mut scene, 2);
    let turn = glam::Quat::from_rotation_y(1.0);
    physics.move_to(lift, Some(Vec3::new(0.0, 3.0, 0.0)), None);
    physics.move_to(lift, None, Some(turn));
    run(&mut physics, &mut scene, 1);
    let t = scene.transform(lift);
    assert!(
        (t.position - Vec3::new(0.0, 3.0, 0.0)).length() < 1e-4,
        "{}",
        t.position
    );
    assert!(t.rotation.angle_between(turn) < 1e-4);
    physics.move_to(lift, Some(Vec3::new(1.0, 3.0, 0.0)), None);
    run(&mut physics, &mut scene, 1);
    let t = scene.transform(lift);
    assert!((t.position.x - 1.0).abs() < 1e-4 && t.rotation.angle_between(turn) < 1e-4);
}

/// A ramp tile (a mesh sloping down 0.25 m over its metre, like a kit's ramp piece) and level
/// tiles after it: a ball let go at its top rolls down and on along the level ones, never
/// kicked up where the slope meets them, and goes on further than it came down.
#[test]
fn balls_roll_down_a_ramp_tile_and_on_across_the_level_ones() {
    use umbara_assets::mesh::MeshData;
    for continuous in [false, true] {
        let mut scene = Scene::new("t");
        let mut physics = Physics::default();
        let w = 0.4;
        let ramp = vec![
            [-0.5, 0.25, -w],
            [0.5, 0.0, -w],
            [0.5, 0.0, w],
            [-0.5, 0.25, w],
        ];
        let flat = vec![
            [-0.5, 0.0, -w],
            [0.5, 0.0, -w],
            [0.5, 0.0, w],
            [-0.5, 0.0, w],
        ];
        let quad = vec![0, 2, 1, 0, 3, 2];
        physics.provide_mesh("ramp", MeshData::new(ramp, None, None, quad.clone()).into());
        physics.provide_mesh("flat", MeshData::new(flat, None, None, quad).into());
        for (x, mesh) in [(0.0, "ramp"), (1.0, "flat"), (2.0, "flat"), (3.0, "flat")] {
            let e = scene.spawn(mesh, None);
            scene.set_transform(e, Transform::from_position(Vec3::new(x, 0.0, 0.0)));
            scene.insert(e, umbara_scene::components::MeshRenderer::with_mesh(mesh));
            scene.insert(
                e,
                Collider {
                    shape: ColliderShape::Mesh,
                    ..Default::default()
                },
            );
        }
        let radius = 0.084;
        let ball = scene.spawn("Ball", None);
        // On the ramp's top, its surface 0.2375 m up at x = -0.45.
        scene.set_transform(
            ball,
            Transform::from_position(Vec3::new(-0.45, 0.2375 + radius + 0.002, 0.0)),
        );
        scene.insert(
            ball,
            RigidBody {
                continuous,
                ..Default::default()
            },
        );
        scene.insert(
            ball,
            Collider {
                shape: ColliderShape::Sphere,
                fit_to_mesh: false,
                radius,
                ..Default::default()
            },
        );
        let mut most_up = 0.0_f32;
        let mut lowest = f32::MAX;
        for _ in 0..120 {
            run(&mut physics, &mut scene, 1);
            most_up = most_up.max(physics.velocity(ball).y);
            lowest = lowest.min(scene.transform(ball).position.y);
        }
        let at = scene.transform(ball).position;
        assert!(
            most_up < 0.05,
            "no kick where the ramp meets the level: {most_up} m/s"
        );
        // Never through the floor: its centre a radius above the level tiles at least.
        assert!(
            lowest > radius - 0.01,
            "it stayed on the tiles: lowest {lowest}"
        );
        assert!(
            at.x > 1.5 && (at.y - radius).abs() < 0.01,
            "rolled on along the level: {at}"
        );
    }
}

/// A pyramid of crates and a column of cans (cylinders) stacked on the floor stand still: after
/// three seconds none has moved a centimetre or turned a degree, and they've gone to sleep.
#[test]
fn stacks_of_crates_and_cans_stand_still() {
    let (mut scene, _) = floor();
    let mut physics = Physics::default();
    let mut stacked = Vec::new();
    // Crates of 0.5 m: 3, 2 and 1 high.
    for (row, n) in [3, 2, 1].into_iter().enumerate() {
        for i in 0..n {
            let x = (i as f32 - (n as f32 - 1.0) / 2.0) * 0.5;
            let e = scene.spawn("Crate", None);
            scene.set_transform(
                e,
                Transform {
                    position: Vec3::new(x, 0.25 + row as f32 * 0.5, 0.0),
                    scale: Vec3::splat(0.5),
                    ..Default::default()
                },
            );
            scene.insert(e, RigidBody::default());
            scene.insert(
                e,
                Collider {
                    fit_to_mesh: false,
                    ..Default::default()
                },
            );
            stacked.push(e);
        }
    }
    // Five cans, 0.12 m tall and 0.033 m round, one on another.
    for i in 0..5 {
        let e = scene.spawn("Can", None);
        scene.set_transform(
            e,
            Transform::from_position(Vec3::new(3.0, 0.06 + i as f32 * 0.12, 0.0)),
        );
        scene.insert(
            e,
            RigidBody {
                mass: 0.05,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Collider {
                shape: ColliderShape::Cylinder,
                fit_to_mesh: false,
                radius: 0.033,
                height: 0.12,
                ..Default::default()
            },
        );
        stacked.push(e);
    }
    let start: Vec<Transform> = stacked.iter().map(|&e| scene.transform(e)).collect();
    run(&mut physics, &mut scene, 180);
    for (e, was) in stacked.iter().zip(&start) {
        let now = scene.transform(*e);
        let name = scene.name(*e);
        assert!(
            now.position.distance(was.position) < 0.01,
            "{name} moved: {} to {}",
            was.position,
            now.position
        );
        assert!(
            now.rotation.angle_between(was.rotation).to_degrees() < 1.0,
            "{name} turned"
        );
        assert!(physics.is_sleeping(*e), "{name} sleeps");
    }
}

/// A rolling ball put back at the start through its transform (a game's reset) is there at
/// the next step: it isn't swept through what's between (a wall it would hit) and goes on
/// from there.
#[test]
fn bodies_put_somewhere_else_go_there_without_passing_between() {
    let (mut scene, _) = floor();
    let mut physics = Physics::default();
    let wall = scene.spawn("Wall", None);
    scene.set_transform(wall, Transform::from_position(Vec3::new(2.0, 0.5, 0.0)));
    scene.insert(
        wall,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(0.2, 1.0, 4.0),
            ..Default::default()
        },
    );
    let ball = scene.spawn("Ball", None);
    scene.set_transform(ball, Transform::from_position(Vec3::new(4.0, 0.1, 0.0)));
    scene.insert(
        ball,
        RigidBody {
            continuous: true,
            ..Default::default()
        },
    );
    scene.insert(
        ball,
        Collider {
            shape: ColliderShape::Sphere,
            fit_to_mesh: false,
            radius: 0.1,
            ..Default::default()
        },
    );
    run(&mut physics, &mut scene, 20);
    physics.add_force(ball, Vec3::new(1.0, 0.0, 0.0), ForceMode::VelocityChange);
    run(&mut physics, &mut scene, 10);
    // Back to the start, past the wall.
    scene.set_transform(ball, Transform::from_position(Vec3::new(0.0, 0.1, 0.0)));
    let contacts = run(&mut physics, &mut scene, 1);
    let at = scene.transform(ball).position;
    assert!(
        at.x < 0.1 && (at.y - 0.1).abs() < 0.01,
        "at the start: {at}"
    );
    assert!(
        contacts.iter().all(|c| c.entity != wall && c.other != wall),
        "it didn't touch the wall on the way"
    );
    // And it rolls on from there (as fast as it went).
    run(&mut physics, &mut scene, 30);
    assert!(scene.transform(ball).position.x > 0.2);
}

/// A crate on a kinematic lift goes up with it and stays on it.
#[test]
fn crates_ride_lifts() {
    let (mut scene, _) = floor();
    let mut physics = Physics::default();
    let lift = scene.spawn("Lift", None);
    scene.set_transform(lift, Transform::from_position(Vec3::new(0.0, 0.1, 0.0)));
    scene.insert(
        lift,
        RigidBody {
            body_type: umbara_scene::components::BodyType::Kinematic,
            ..Default::default()
        },
    );
    scene.insert(
        lift,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(2.0, 0.2, 2.0),
            ..Default::default()
        },
    );
    let c = crate_at(&mut scene, 0.71);
    run(&mut physics, &mut scene, 30);
    // Up 2 m over two seconds.
    for i in 1..=120 {
        physics.move_to(
            lift,
            Some(Vec3::new(0.0, 0.1 + 2.0 * i as f32 / 120.0, 0.0)),
            None,
        );
        run(&mut physics, &mut scene, 1);
    }
    run(&mut physics, &mut scene, 30);
    let at = scene.transform(c).position;
    assert!(
        (at.y - 2.7).abs() < 0.03 && at.x.abs() < 0.05,
        "on the lift: {at}"
    );
}

/// A body's mass changed while playing (its centre of mass and inertia its colliders'):
/// it weighs what it now says.
#[test]
fn a_mass_changed_while_playing_is_the_bodys() {
    let (mut scene, _) = floor();
    let c = crate_at(&mut scene, 0.5);
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 2);
    assert!((physics.mass(c) - 1.0).abs() < 1e-4, "{}", physics.mass(c));
    let mut rb = scene.get::<RigidBody>(c).unwrap_or_default();
    rb.mass = 5.0;
    scene.insert(c, rb);
    run(&mut physics, &mut scene, 1);
    assert!((physics.mass(c) - 5.0).abs() < 1e-4, "{}", physics.mass(c));
}

/// A rigid body held to the world by a fixed joint, its anchor a meter up in its own space,
/// scaled and turned: it stays where and as it was put.
fn held_to_the_world(scale: Vec3, turn: Quat) -> (Vec3, Quat) {
    let mut scene = Scene::new("t");
    let c = crate_at(&mut scene, 0.0);
    let start = Vec3::new(0.0, 5.0, 0.0);
    scene.set_transform(
        c,
        Transform {
            position: start,
            rotation: turn,
            scale,
        },
    );
    scene.insert(
        c,
        Joint {
            kind: JointKind::Fixed,
            anchor: Vec3::new(0.0, 1.0, 0.0),
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 60);
    let t = scene.transform(c);
    (t.position - start, t.rotation)
}

#[test]
fn joint_anchors_are_scaled_with_their_entity() {
    let (moved, _) = held_to_the_world(Vec3::splat(2.0), Quat::IDENTITY);
    assert!(moved.length() < 0.05, "it stays where it was: {moved}");
}

#[test]
fn joints_keep_the_turn_their_bodies_start_with() {
    let turn = Quat::from_rotation_y(0.8) * Quat::from_rotation_x(0.3);
    let (moved, now) = held_to_the_world(Vec3::ONE, turn);
    assert!(moved.length() < 0.05, "it stays where it was: {moved}");
    assert!(
        now.angle_between(turn) < 0.01,
        "and as it was turned: {now}"
    );
    // Between two bodies too: a crate held to another, turned another way, hangs as it was.
    let mut scene = Scene::new("t");
    let base = scene.spawn("Base", None);
    scene.set_transform(base, Transform::from_position(Vec3::new(0.0, 5.0, 0.0)));
    scene.insert(
        base,
        Collider {
            fit_to_mesh: false,
            ..Default::default()
        },
    );
    let c = crate_at(&mut scene, 0.0);
    scene.set_transform(
        c,
        Transform {
            position: Vec3::new(0.0, 3.0, 0.0),
            rotation: turn,
            scale: Vec3::ONE,
        },
    );
    let base_id = scene.id(base);
    scene.insert(
        c,
        Joint {
            kind: JointKind::Fixed,
            connected: base_id,
            connected_anchor: Vec3::new(0.0, -2.0, 0.0),
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 60);
    let t = scene.transform(c);
    assert!((t.position.y - 3.0).abs() < 0.05, "{}", t.position);
    assert!(t.rotation.angle_between(turn) < 0.01, "{}", t.rotation);
}

/// The body a joint holds to made again as another kind (a lone collider given a rigid body
/// of its own): the joint is made again with it, and still holds.
#[test]
fn joints_hold_on_when_a_body_is_made_again() {
    let mut scene = Scene::new("t");
    let base = scene.spawn("Base", None);
    scene.set_transform(base, Transform::from_position(Vec3::new(0.0, 5.0, 0.0)));
    scene.insert(
        base,
        Collider {
            fit_to_mesh: false,
            ..Default::default()
        },
    );
    let c = crate_at(&mut scene, 3.0);
    let base_id = scene.id(base);
    scene.insert(
        c,
        Joint {
            kind: JointKind::Fixed,
            connected: base_id,
            connected_anchor: Vec3::new(0.0, -2.0, 0.0),
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 10);
    scene.insert(
        base,
        RigidBody {
            body_type: BodyType::Static,
            ..Default::default()
        },
    );
    run(&mut physics, &mut scene, 60);
    let y = scene.transform(c).position.y;
    assert!((y - 3.0).abs() < 0.05, "still held: {y}");
    assert_eq!(physics.world.impulse_joints.len(), 1);
}

/// Bodies under bodies, both falling: each entity is where its body is, whichever order the
/// bodies are kept in (a parent written after its child carried the child off).
#[test]
fn bodies_under_bodies_are_where_their_bodies_are() {
    let mut scene = Scene::new("t");
    let mut pairs = Vec::new();
    for i in 0..12 {
        let parent = crate_at(&mut scene, 10.0);
        scene.set_transform(
            parent,
            Transform::from_position(Vec3::new(i as f32 * 3.0, 10.0, 0.0)),
        );
        let child = crate_at(&mut scene, 0.0);
        scene.set_parent(child, Some(parent), None);
        scene.set_transform(child, Transform::from_position(Vec3::new(1.5, 0.0, 0.0)));
        pairs.push((parent, child));
    }
    let mut physics = Physics::default();
    for _ in 0..10 {
        physics.sync(&scene);
        physics.step(&mut scene, DT);
        for &(parent, child) in &pairs {
            for e in [parent, child] {
                let (p, _, _) = global(&scene, e);
                let Some(body) = physics.bodies.get(&e) else {
                    unreachable!()
                };
                let at = gv(physics.world.bodies[body.handle].position().translation);
                assert!(p.distance(at) < 1e-3, "{p} against its body's {at}");
            }
        }
        // And drawn between steps.
        physics.unsmooth(&mut scene);
        physics.interpolate(&mut scene, 0.5);
        for &(parent, child) in &pairs {
            let (pp, _, _) = global(&scene, parent);
            let (cp, _, _) = global(&scene, child);
            assert!(
                (cp - pp - Vec3::new(1.5, 0.0, 0.0)).length() < 1e-3,
                "{pp} {cp}"
            );
        }
        physics.unsmooth(&mut scene);
    }
}

/// A character's own colliders (a shield on a child) don't stop it.
#[test]
fn characters_are_not_stopped_by_their_own_colliders() {
    let (mut scene, _) = floor();
    let player = scene.spawn("Player", None);
    scene.set_transform(player, Transform::from_position(Vec3::new(0.0, 0.05, 0.0)));
    scene.insert(player, CharacterController::default());
    let shield = scene.spawn("Shield", Some(player));
    scene.set_transform(shield, Transform::from_position(Vec3::new(0.8, 1.0, 0.0)));
    scene.insert(
        shield,
        Collider {
            fit_to_mesh: false,
            size: Vec3::new(0.2, 1.0, 1.0),
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 2);
    for _ in 0..30 {
        physics.sync(&scene);
        physics.move_character(&mut scene, player, Vec3::new(0.1, -0.1, 0.0), DT);
        physics.step(&mut scene, DT);
    }
    let x = scene.transform(player).position.x;
    assert!(x > 2.9, "walked on, its shield with it: {x}");
}

/// A wedge (a corner of a cube) on the positive side of x.
fn wedge() -> Arc<MeshData> {
    Arc::new(MeshData {
        positions: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
        indices: vec![0, 2, 1, 0, 1, 3, 0, 3, 2, 1, 2, 3],
        min: Vec3::ZERO,
        max: Vec3::ONE,
        ..Default::default()
    })
}

#[test]
fn mirrored_mesh_colliders_are_mirrored() {
    for shape in [
        ColliderShape::ConvexHull,
        ColliderShape::Mesh,
        ColliderShape::Optimized,
    ] {
        let mut scene = Scene::new("t");
        let e = scene.spawn("Wedge", None);
        scene.set_transform(
            e,
            Transform {
                scale: Vec3::new(-1.0, 1.0, 1.0),
                ..Default::default()
            },
        );
        scene.insert(e, MeshRenderer::with_mesh("test:wedge"));
        scene.insert(
            e,
            Collider {
                shape,
                ..Default::default()
            },
        );
        let mut physics = Physics::default();
        physics.ask_meshes(&scene);
        physics.provide_mesh("test:wedge", wedge());
        run(&mut physics, &mut scene, 1);
        let down = |x: f32| {
            physics
                .raycast(Vec3::new(x, 5.0, 0.2), Vec3::NEG_Y, 10.0, u32::MAX, false)
                .map(|h| h.entity)
        };
        assert_eq!(down(-0.2), Some(e), "{shape:?} is on the negative side");
        assert_eq!(down(0.2), None, "{shape:?} isn't on the positive side");
    }
}

/// Bounds fitted to a mesh off its centre, mirrored: the box is on the mirrored side.
#[test]
fn mirrored_fitted_colliders_are_mirrored() {
    let mut scene = Scene::new("t");
    let e = scene.spawn("Wedge", None);
    scene.set_transform(
        e,
        Transform {
            scale: Vec3::new(-1.0, 1.0, 1.0),
            ..Default::default()
        },
    );
    scene.insert(e, MeshRenderer::with_mesh("test:wedge"));
    scene.insert(e, Collider::default());
    let mut physics = Physics::default();
    physics.ask_meshes(&scene);
    physics.provide_mesh("test:wedge", wedge());
    run(&mut physics, &mut scene, 1);
    let down = |x: f32| {
        physics
            .raycast(Vec3::new(x, 5.0, 0.5), Vec3::NEG_Y, 10.0, u32::MAX, false)
            .is_some()
    };
    assert!(down(-0.5) && !down(0.5));
}

/// An entity scaled to nothing, or under one: no NaN reaches the world or the scene.
#[test]
fn bodies_scaled_to_nothing_stay_numbers() {
    let (mut scene, _) = floor();
    let flat = crate_at(&mut scene, 2.0);
    scene.set_transform(
        flat,
        Transform {
            position: Vec3::new(0.0, 2.0, 0.0),
            rotation: Quat::from_rotation_y(0.5),
            scale: Vec3::new(0.0, 1.0, 1.0),
        },
    );
    let holder = scene.spawn("Holder", None);
    let inside = crate_at(&mut scene, 0.0);
    scene.set_parent(inside, Some(holder), None);
    // Scaled to nothing once the crate is under it.
    scene.set_transform(
        holder,
        Transform {
            position: Vec3::new(5.0, 2.0, 0.0),
            scale: Vec3::ZERO,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 30);
    for e in [flat, inside] {
        let t = scene.transform(e);
        assert!(
            t.position.is_finite() && t.rotation.is_finite(),
            "{}: {t:?}",
            scene.name(e)
        );
    }
    let (_, r, _) = global(&scene, flat);
    assert!(r.is_finite());
    for (_, b) in physics.world.bodies.iter() {
        assert!(b.translation().is_finite() && b.rotation().is_finite());
    }
    assert!(
        physics
            .raycast(Vec3::new(3.0, 5.0, 0.0), Vec3::NEG_Y, 10.0, u32::MAX, false)
            .is_some(),
        "the floor is still met"
    );
}

/// A layer that collides with nothing is still found by queries that ask for it.
#[test]
fn queries_find_layers_that_collide_with_nothing() {
    let (mut scene, ground) = floor();
    scene.set_layer(ground, 6);
    let mut settings = PhysicsSettings::default();
    for other in 0..32 {
        settings.set_collides(6, other, false);
    }
    assert_eq!(settings.mask(6), 0);
    let mut physics = Physics::new(settings);
    run(&mut physics, &mut scene, 1);
    let from = Vec3::new(0.0, 5.0, 0.0);
    let hit = physics.raycast(from, Vec3::NEG_Y, 10.0, 1 << 6, false);
    assert_eq!(hit.map(|h| h.entity), Some(ground));
    assert!(
        physics
            .raycast(from, Vec3::NEG_Y, 10.0, !(1 << 6), false)
            .is_none()
    );
    assert_eq!(
        physics.overlap_sphere(Vec3::ZERO, 0.2, 1 << 6, false),
        vec![ground]
    );
}

/// Each body's colliders gathered at once are those found by looking through all of them
/// body by body, in the same order; and a collider's body is found as by looking through
/// every body.
#[test]
fn bodies_colliders_are_gathered_as_by_searching() {
    let (mut scene, _) = floor();
    for i in 0..6 {
        let c = crate_at(&mut scene, 2.0 + i as f32 * 1.5);
        for k in 0..i {
            let part = scene.spawn("Part", Some(c));
            scene.set_transform(
                part,
                Transform::from_position(Vec3::new(k as f32 * 0.3, 0.0, 0.0)),
            );
            scene.insert(
                part,
                Collider {
                    fit_to_mesh: false,
                    size: Vec3::splat(0.2),
                    ..Default::default()
                },
            );
        }
    }
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 30);
    let all: Vec<Entity> = physics.bodies.keys().copied().collect();
    let gathered = physics.attached_colliders(&all);
    for e in physics.bodies.keys() {
        let mut searched: Vec<ColliderHandle> = physics
            .colliders
            .values()
            .filter(|c| c.body == *e)
            .map(|c| c.handle)
            .collect();
        searched.sort_by_key(|h| h.into_raw_parts());
        assert_eq!(gathered.get(e).cloned().unwrap_or_default(), searched);
    }
    for (h, _) in physics.world.colliders.iter() {
        let searched = physics
            .world
            .colliders
            .get(h)
            .and_then(|c| c.parent())
            .and_then(|parent| {
                physics
                    .bodies
                    .iter()
                    .find(|(_, b)| b.handle == parent)
                    .map(|(e, _)| *e)
            });
        assert_eq!(physics.body_entity(h), searched);
    }
}

/// A cloth over the floor falls onto it and rests there; switched off, it's drawn as its
/// mesh again.
#[test]
fn cloth_falls_onto_colliders() {
    use umbara_scene::deform::{Cloth, ClothPins, ClothPose};
    let (mut scene, _) = floor();
    let sheet = scene.spawn("Sheet", None);
    scene.set_transform(sheet, Transform::from_position(Vec3::new(0.0, 1.0, 0.0)));
    scene.insert(
        sheet,
        MeshRenderer {
            mesh: umbara_scene::components::MeshRef::new("builtin:plane"),
            ..Default::default()
        },
    );
    scene.insert(
        sheet,
        Cloth {
            pins: ClothPins::None,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 1);
    assert_eq!(physics.cloths(), 0, "waiting for its mesh");
    assert_eq!(physics.wanted_meshes(), ["builtin:plane"]);
    let Some(plane) = umbara_assets::mesh::builtin("plane") else {
        unreachable!()
    };
    physics.provide_mesh("builtin:plane", plane.clone());
    run(&mut physics, &mut scene, 120);
    assert_eq!(physics.cloths(), 1);
    let Some(pose) = scene.get::<ClothPose>(sheet) else {
        unreachable!("posed")
    };
    assert_eq!(pose.positions.len(), plane.positions.len());
    // In its entity's space: a meter above the floor's top.
    let lowest = pose.positions.iter().fold(f32::MAX, |m, p| m.min(p[1]));
    let highest = pose.positions.iter().fold(f32::MIN, |m, p| m.max(p[1]));
    assert!(
        lowest > -1.0 && highest < -0.9,
        "on the floor: {lowest} {highest}"
    );
    let mut c = scene.get::<Cloth>(sheet).unwrap_or_default();
    c.enabled = false;
    scene.insert(sheet, c);
    run(&mut physics, &mut scene, 1);
    assert_eq!(physics.cloths(), 0);
    assert!(scene.get::<ClothPose>(sheet).is_none());
}

// ---- Joint motors and breaking ----

/// A crate on a hinge to the world (round `axis`, its pivot `arm` from its centre), with a
/// motor.
fn hinged(axis: Vec3, arm: Vec3, motor: JointMotor, speed: f32, target: f32) -> (Scene, Entity) {
    let mut scene = Scene::new("t");
    let c = crate_at(&mut scene, 5.0);
    scene.insert(
        c,
        Joint {
            kind: JointKind::Hinge,
            axis,
            anchor: arm,
            motor,
            motor_speed: speed,
            motor_target: target,
            motor_force: 1000.0,
            ..Default::default()
        },
    );
    (scene, c)
}

fn angle(physics: &Physics, e: Entity) -> f32 {
    let Some(a) = physics.joint_position(e) else {
        unreachable!("a working hinge")
    };
    a
}

/// A wheel on an upright axle turns at its motor's speed: its angle, and the crate's own.
#[test]
fn a_speed_motor_turns_a_hinge_at_its_speed() {
    let (mut scene, c) = hinged(Vec3::Y, Vec3::ZERO, JointMotor::Speed, 90.0, 0.0);
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 30);
    let a = angle(&physics, c);
    run(&mut physics, &mut scene, 60);
    let turned = angle(&physics, c) - a;
    assert!((turned - 90.0).abs() < 3.0, "90° in a second: {turned}");
    let (yaw, _, _) = scene.transform(c).rotation.to_euler(glam::EulerRot::YXZ);
    assert!(
        (yaw.to_degrees() - angle(&physics, c)).abs() < 1.0,
        "the crate turned as much: {}",
        yaw.to_degrees()
    );
    // Stopped by its limits, at the limit (its angle measured as the limits are).
    let (mut scene, c) = hinged(Vec3::Y, Vec3::ZERO, JointMotor::Speed, 90.0, 0.0);
    let mut j = scene.get::<Joint>(c).unwrap_or_default();
    j.use_limits = true;
    j.min_limit = -10.0;
    j.max_limit = 45.0;
    scene.insert(c, j);
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 120);
    assert!(
        (angle(&physics, c) - 45.0).abs() < 1.5,
        "{}",
        angle(&physics, c)
    );
    j.motor_speed = -90.0;
    scene.insert(c, j);
    run(&mut physics, &mut scene, 120);
    assert!(
        (angle(&physics, c) + 10.0).abs() < 1.5,
        "{}",
        angle(&physics, c)
    );
}

/// A lever sticking out from its pivot, under gravity: a position motor lifts it to its
/// target, no faster than its speed, and holds it there; too weak a motor can't.
#[test]
fn a_position_motor_lifts_a_lever_to_its_target_and_holds_it() {
    let (mut scene, c) = hinged(
        Vec3::Z,
        Vec3::new(-1.5, 0.0, 0.0),
        JointMotor::Position,
        60.0,
        50.0,
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 30);
    let half = angle(&physics, c);
    assert!(half > 15.0 && half < 32.0, "at most 60°/s: {half}");
    run(&mut physics, &mut scene, 150);
    let a = angle(&physics, c);
    assert!((a - 50.0).abs() < 1.0, "there: {a}");
    let p = scene.transform(c).position;
    let lifted = 1.5 * 50f32.to_radians().sin();
    assert!(
        (p.y - 5.0 - lifted).abs() < 0.05,
        "the lever up as much: {p}"
    );
    // Too weak (a newton-meter for a crate 1.5 m out): it sags.
    let mut j = scene.get::<Joint>(c).unwrap_or_default();
    j.motor_force = 1.0;
    scene.insert(c, j);
    let mut lowest = f32::MAX;
    for _ in 0..90 {
        run(&mut physics, &mut scene, 1);
        lowest = lowest.min(scene.transform(c).position.y);
    }
    assert!(lowest < 4.0, "swings down: {lowest}");
}

/// A motor changed as the game runs is set on the joint as it is (not made again from the
/// bodies' turn then): sent back to 0, the wheel turns back to where it started.
#[test]
fn changing_a_motor_keeps_the_joint() {
    let (mut scene, c) = hinged(Vec3::Y, Vec3::ZERO, JointMotor::Speed, 90.0, 0.0);
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 60);
    assert!(angle(&physics, c) > 60.0);
    let mut j = scene.get::<Joint>(c).unwrap_or_default();
    j.motor = JointMotor::Position;
    j.motor_target = 0.0;
    scene.insert(c, j);
    run(&mut physics, &mut scene, 120);
    assert!(angle(&physics, c).abs() < 1.0, "{}", angle(&physics, c));
    let r = scene.transform(c).rotation;
    assert!(
        r.angle_between(Quat::IDENTITY) < 0.03,
        "back as it was: {r}"
    );
    // Off: it spins on as it was pushed.
    j.motor = JointMotor::Speed;
    scene.insert(c, j);
    run(&mut physics, &mut scene, 30);
    j.motor = JointMotor::Off;
    scene.insert(c, j);
    let a = angle(&physics, c);
    run(&mut physics, &mut scene, 30);
    assert!(angle(&physics, c) - a > 30.0, "coasts: {a}");
}

/// A platform on an upright slider goes up to its target at its speed.
#[test]
fn a_slider_motor_lifts_a_platform() {
    let mut scene = Scene::new("t");
    let c = crate_at(&mut scene, 1.0);
    scene.insert(
        c,
        Joint {
            kind: JointKind::Slider,
            axis: Vec3::Y,
            motor: JointMotor::Position,
            motor_speed: 1.0,
            motor_target: 2.0,
            motor_force: 1000.0,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 60);
    let y = scene.transform(c).position.y;
    assert!(y > 1.7 && y < 2.05, "a meter a second at most: {y}");
    run(&mut physics, &mut scene, 180);
    let y = scene.transform(c).position.y;
    assert!((y - 3.0).abs() < 0.02, "there: {y}");
    let Some(at) = physics.joint_position(c) else {
        unreachable!()
    };
    assert!((at - 2.0).abs() < 0.02, "{at}");
}

/// A crate hung from a fixed joint holds its weight; asked to break below that, the joint
/// breaks: switched off on its entity, told, and the crate falls.
#[test]
fn joints_break_when_held_harder_than_they_may() {
    let mut scene = Scene::new("t");
    let c = crate_at(&mut scene, 5.0);
    scene.insert(
        c,
        Joint {
            kind: JointKind::Fixed,
            anchor: Vec3::new(0.0, 1.0, 0.0),
            break_force: 1000.0,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 60);
    let weight = physics.mass(c) * 9.81;
    let Some((force, torque)) = physics.joint_force(c) else {
        unreachable!()
    };
    assert!(
        (force - weight).abs() < weight * 0.05,
        "{force} for {weight}"
    );
    assert!(torque < 1.0, "{torque}");
    assert!(physics.take_broken_joints().is_empty());
    let mut j = scene.get::<Joint>(c).unwrap_or_default();
    j.break_force = weight * 0.8;
    scene.insert(c, j);
    physics.sync(&scene);
    physics.step(&mut scene, DT);
    let broken = physics.take_broken_joints();
    assert_eq!(broken.len(), 1);
    assert_eq!(broken[0].entity, c);
    assert!(broken[0].force > weight * 0.8);
    assert!(scene.get::<Joint>(c).is_some_and(|j| !j.enabled));
    run(&mut physics, &mut scene, 30);
    assert!(scene.transform(c).position.y < 4.0, "falls");
    assert_eq!(physics.stats().joints, 0);
    // A torque too: a crate held out from a fixed joint twists it.
    let mut scene = Scene::new("t");
    let c = crate_at(&mut scene, 5.0);
    scene.insert(
        c,
        Joint {
            kind: JointKind::Fixed,
            anchor: Vec3::new(-2.0, 0.0, 0.0),
            break_torque: weight * 1.5,
            ..Default::default()
        },
    );
    let mut physics = Physics::default();
    run(&mut physics, &mut scene, 10);
    assert!(
        scene.get::<Joint>(c).is_some_and(|j| !j.enabled),
        "2 m out: twice the torque: {:?} for {weight}",
        physics.joint_force(c)
    );
}

/// A rope bridge: planks in a row, each tied to the one before by a ball joint at their
/// edge (the first and last to the world). Built straight, it drops into its sag and swings,
/// its joints pulling with up to some 60 times a plank's weight as it does: breaking at 80
/// times, it holds; a heavy crate dropped on it breaks it.
#[test]
fn a_rope_bridge_holds_until_a_heavy_crate_lands_on_it() {
    let build = |heavy: bool| {
        let mut scene = Scene::new("t");
        let mut planks = Vec::new();
        for i in 0..8 {
            let p = scene.spawn("Plank", None);
            scene.set_transform(
                p,
                Transform {
                    position: Vec3::new(i as f32 * 1.0 + 0.5, 5.0, 0.0),
                    scale: Vec3::new(0.95, 0.1, 1.0),
                    ..Default::default()
                },
            );
            scene.insert(p, RigidBody::default());
            scene.insert(
                p,
                Collider {
                    fit_to_mesh: false,
                    ..Default::default()
                },
            );
            let previous = planks.last().map_or(EntityId(0), |&q| scene.id(q));
            scene.insert(
                p,
                Joint {
                    kind: JointKind::Ball,
                    connected: previous,
                    // Its left edge (in its scaled space: half a unit), to the previous one's
                    // right edge.
                    anchor: Vec3::new(-0.5 / 0.95, 0.0, 0.0),
                    connected_anchor: Vec3::new(0.5 / 0.95, 0.0, 0.0),
                    break_force: 0.0,
                    ..Default::default()
                },
            );
            planks.push(p);
        }
        let last = planks[planks.len() - 1];
        let mut physics = Physics::default();
        physics.sync(&scene);
        let weight = physics.mass(planks[0]) * 9.81;
        for &p in &planks {
            let mut j = scene.get::<Joint>(p).unwrap_or_default();
            j.break_force = weight * 80.0;
            scene.insert(p, j);
        }
        // The far end, tied to a post.
        let tail = scene.spawn("Post", None);
        scene.set_transform(tail, Transform::from_position(Vec3::new(8.0, 5.0, 0.0)));
        scene.insert(
            tail,
            Joint {
                kind: JointKind::Ball,
                connected: scene.id(last),
                connected_anchor: Vec3::new(0.5 / 0.95, 0.0, 0.0),
                ..Default::default()
            },
        );
        scene.insert(
            tail,
            RigidBody {
                body_type: BodyType::Static,
                ..Default::default()
            },
        );
        scene.insert(
            tail,
            Collider {
                fit_to_mesh: false,
                size: Vec3::splat(0.1),
                ..Default::default()
            },
        );
        if heavy {
            let c = crate_at(&mut scene, 7.0);
            scene.set_transform(c, Transform::from_position(Vec3::new(4.0, 7.0, 0.0)));
            let mut rb = scene.get::<RigidBody>(c).unwrap_or_default();
            rb.mass = 200.0;
            scene.insert(c, rb);
        }
        let mut broken = Vec::new();
        for _ in 0..240 {
            physics.sync(&scene);
            physics.step(&mut scene, DT);
            broken.extend(physics.take_broken_joints());
        }
        (scene, planks, broken)
    };
    let (scene, planks, broken) = build(false);
    assert!(broken.is_empty(), "holds itself: {broken:?}");
    let middle = scene.transform(planks[4]).position.y;
    assert!(middle < 5.0 && middle > 3.5, "sags: {middle}");
    let (_, _, broken) = build(true);
    assert!(!broken.is_empty(), "a 200 kg crate breaks it");
}
