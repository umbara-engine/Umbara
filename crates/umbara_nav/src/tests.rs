//! Navmeshes baked from small worlds, and paths and agents on them.

use glam::{Mat4, Vec3};

use crate::*;

/// What's there, or the test fails (the lints keep `unwrap` out).
trait Must<T> {
    fn must(self) -> T;
}

impl<T> Must<T> for Option<T> {
    fn must(self) -> T {
        self.unwrap_or_else(|| unreachable!("nothing there"))
    }
}

impl<T, E: std::fmt::Debug> Must<T> for Result<T, E> {
    fn must(self) -> T {
        match self {
            Ok(v) => v,
            Err(e) => unreachable!("{e:?}"),
        }
    }
}

/// Two triangles: a floor from `lo` to `hi` (x and z) at height `y`, facing up.
pub fn floor(lo: (f32, f32), hi: (f32, f32), y: f32) -> Vec<[Vec3; 3]> {
    let a = Vec3::new(lo.0, y, lo.1);
    let b = Vec3::new(hi.0, y, lo.1);
    let c = Vec3::new(hi.0, y, hi.1);
    let d = Vec3::new(lo.0, y, hi.1);
    vec![[a, c, b], [a, d, c]]
}

/// A box's twelve triangles, its faces facing out.
pub fn cube(lo: Vec3, hi: Vec3) -> Vec<[Vec3; 3]> {
    let p = |x: usize, y: usize, z: usize| {
        Vec3::new(
            if x == 0 { lo.x } else { hi.x },
            if y == 0 { lo.y } else { hi.y },
            if z == 0 { lo.z } else { hi.z },
        )
    };
    let quads = [
        [p(0, 1, 0), p(0, 1, 1), p(1, 1, 1), p(1, 1, 0)], // top
        [p(0, 0, 0), p(1, 0, 0), p(1, 0, 1), p(0, 0, 1)], // bottom
        [p(0, 0, 0), p(0, 1, 0), p(1, 1, 0), p(1, 0, 0)], // -z
        [p(0, 0, 1), p(1, 0, 1), p(1, 1, 1), p(0, 1, 1)], // +z
        [p(0, 0, 0), p(0, 0, 1), p(0, 1, 1), p(0, 1, 0)], // -x
        [p(1, 0, 0), p(1, 1, 0), p(1, 1, 1), p(1, 0, 1)], // +x
    ];
    quads
        .iter()
        .flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
        .collect()
}

fn settings() -> BakeSettings {
    BakeSettings {
        tile_size: 32,
        ..BakeSettings::default()
    }
}

fn reach() -> Vec3 {
    Vec3::new(1.0, 2.0, 1.0)
}

fn polys_up(mesh: &NavMesh) {
    for k in 0..mesh.tile_count() {
        let t = mesh.tile(k).must();
        for p in &t.polys {
            let v: Vec<Vec3> = p.verts.iter().map(|&i| t.verts[i as usize]).collect();
            let n = v.len();
            for i in 0..n {
                let (a, b, c) = (v[i], v[(i + 1) % n], v[(i + 2) % n]);
                let cross = (b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z);
                assert!(
                    cross >= -1e-4,
                    "polygons are convex and counter-clockwise: {v:?}"
                );
            }
        }
    }
}

/// A bake tells how many of its tiles are done, and stops when told to: an error, no mesh.
#[test]
fn a_bake_tells_its_progress_and_stops_when_told() {
    use std::sync::Mutex;
    let src = Source {
        tris: floor((0.0, 0.0), (20.0, 20.0), 0.0),
        volumes: Vec::new(),
    };
    let seen = Mutex::new(Vec::new());
    let mesh = NavMesh::bake_with(&src, settings(), Vec::new(), Vec::new(), &|done, all| {
        seen.lock().must().push((done, all));
        true
    })
    .must();
    let seen = seen.into_inner().must();
    assert_eq!(seen.len(), mesh.tile_count(), "once a tile");
    assert!(seen.iter().all(|&(_, all)| all == mesh.tile_count()));
    assert!(seen.iter().any(|&(done, all)| done == all), "to the end");
    let stopped = NavMesh::bake_with(&src, settings(), Vec::new(), Vec::new(), &|_, _| false);
    assert!(stopped.is_err());
}

#[test]
fn a_floor_is_walkable_but_its_rim() {
    let src = Source {
        tris: floor((0.0, 0.0), (10.0, 10.0), 0.0),
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    assert!(mesh.poly_count() > 0);
    polys_up(&mesh);
    // Near the middle, it's there; within the agent's radius of the floor's edge, not.
    assert!(mesh.height_at(Vec3::new(5.0, 0.0, 5.0), 0.5).is_some());
    assert!(mesh.height_at(Vec3::new(0.15, 0.0, 5.0), 0.5).is_none());
    assert!(mesh.height_at(Vec3::new(0.6, 0.0, 5.0), 0.5).is_some());
    // Across several tiles (32 cells of 0.2 m), straight through.
    let path = mesh
        .find_path(Vec3::new(1.0, 0.0, 1.0), Vec3::new(9.0, 0.0, 9.0), reach())
        .must();
    assert!(path.complete);
    assert_eq!(path.points.len(), 2, "{:?}", path.points);
    assert!((path.length() - 8.0 * 2f32.sqrt()).abs() < 0.05);
}

#[test]
fn paths_go_around_what_stands_in_the_way() {
    let mut tris = floor((0.0, 0.0), (12.0, 12.0), 0.0);
    // A wall across the middle, with a gap at its +x end.
    tris.extend(cube(Vec3::new(-1.0, 0.0, 5.5), Vec3::new(9.0, 2.0, 6.5)));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    polys_up(&mesh);
    let path = mesh
        .find_path(Vec3::new(2.0, 0.0, 2.0), Vec3::new(2.0, 0.0, 10.0), reach())
        .must();
    assert!(path.complete);
    // Around the wall's end: two corners near (9.4, 5.1) and (9.4, 6.9).
    assert!(path.points.len() >= 4, "{:?}", path.points);
    for w in &path.points[1..path.points.len() - 1] {
        assert!(
            w.pos.x > 9.0 && w.pos.x < 10.0,
            "a corner by the wall's end: {w:?}"
        );
    }
    assert!(
        path.length() > 17.0 && path.length() < 18.5,
        "{}",
        path.length()
    );
    // A straight line along the ground meets the wall.
    let hit = mesh.raycast(Vec3::new(2.0, 0.0, 2.0), Vec3::new(2.0, 0.0, 10.0), reach());
    let (t, n) = hit.must();
    assert!((t * 8.0 + 2.0 - 5.1).abs() < 0.2, "{t}");
    assert!(n.z < -0.9, "{n}");
    assert!(
        mesh.raycast(Vec3::new(2.0, 0.0, 2.0), Vec3::new(8.0, 0.0, 3.0), reach())
            .is_none()
    );
}

#[test]
fn ramps_and_steps_lead_up_and_cliffs_do_not() {
    // A lower floor, an upper one 2 m up from x = 10, a ramp between them at z 0..3, and
    // a sheer drop elsewhere.
    let mut tris = floor((0.0, 0.0), (6.0, 10.0), 0.0);
    tris.extend(cube(Vec3::new(10.0, 0.0, 0.0), Vec3::new(16.0, 2.0, 10.0)));
    let ramp = [
        Vec3::new(6.0, 0.0, 0.0),
        Vec3::new(10.0, 2.0, 0.0),
        Vec3::new(10.0, 2.0, 3.0),
        Vec3::new(6.0, 0.0, 3.0),
    ];
    tris.push([ramp[0], ramp[2], ramp[1]]);
    tris.push([ramp[0], ramp[3], ramp[2]]);
    // The gap under the cliff (x 6..10, z 3..10) is a floor too, 2 m below.
    tris.extend(floor((6.0, 3.0), (10.0, 10.0), 0.0));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    polys_up(&mesh);
    let up = Vec3::new(14.0, 2.0, 8.0);
    let path = mesh.find_path(Vec3::new(2.0, 0.0, 8.0), up, reach()).must();
    assert!(path.complete);
    // Up the ramp: through z < 3.
    assert!(
        path.points.iter().any(|w| w.pos.z < 3.0),
        "by the ramp: {:?}",
        path.points
    );
    let end = path.points.last().must().pos;
    assert!((end.y - 2.0).abs() < 0.2, "on the upper floor: {end}");
    // Corners lie on the ground they were baked from (not up to a cell above it): on the
    // floors, and on the ramp where it is.
    for k in 0..mesh.tile_count() {
        for v in &mesh.tile(k).must().verts {
            let on_ramp = v.x > 6.0 && v.x < 10.0 && v.z < 3.0;
            let want = if on_ramp {
                (v.x - 6.0) * 0.5
            } else if v.x >= 10.0 {
                2.0
            } else {
                0.0
            };
            assert!((v.y - want).abs() < 0.01, "a corner off the ground: {v}");
        }
    }
    // Heights in between follow.
    let h = mesh.height_at(Vec3::new(3.0, 0.2, 5.0), 0.5).must();
    assert!(h.abs() < 0.01, "{h}");
}

#[test]
fn off_mesh_links_cross_gaps() {
    let mut tris = floor((0.0, 0.0), (5.0, 5.0), 0.0);
    tris.extend(floor((7.0, 0.0), (12.0, 5.0), 0.0));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let jump = OffMeshLink {
        start: Vec3::new(4.4, 0.0, 2.5),
        end: Vec3::new(7.6, 0.0, 2.5),
        bidirectional: false,
        cost: 1.0,
        owner: 7,
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    let from = Vec3::new(1.0, 0.0, 2.5);
    let to = Vec3::new(11.0, 0.0, 2.5);
    let path = mesh.find_path(from, to, reach()).must();
    assert!(!path.complete, "no way across without the link");
    let mut mesh = mesh;
    mesh.set_offmesh_links(vec![jump]);
    let path = mesh.find_path(from, to, reach()).must();
    assert!(path.complete);
    let at = path.points.iter().position(|w| w.link == Some(0)).must();
    assert!(path.points[at].pos.distance(jump.start) < 0.5);
    assert!(path.points[at + 1].pos.distance(jump.end) < 0.5);
    // One way only.
    let back = mesh.find_path(to, from, reach()).must();
    assert!(!back.complete);
}

#[test]
fn areas_cost_more_and_unwalkable_volumes_cut_the_ground() {
    let tris = floor((0.0, 0.0), (12.0, 12.0), 0.0);
    // Mud in the middle (area 2, costing 10 per meter).
    let mud = Volume {
        to_local: Mat4::from_scale_rotation_translation(
            Vec3::new(4.0, 4.0, 12.0),
            glam::Quat::IDENTITY,
            Vec3::new(6.0, 0.0, 6.0),
        )
        .inverse(),
        area: 2,
    };
    let src = Source {
        tris: tris.clone(),
        volumes: vec![mud],
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), vec![0.0, 1.0, 10.0]).must();
    // The mud spans the whole width: crossing it can't be helped, but it's crossed straight.
    let path = mesh
        .find_path(Vec3::new(1.0, 0.0, 3.0), Vec3::new(11.0, 0.0, 9.0), reach())
        .must();
    assert!(path.complete);
    let mud_poly = mesh.nearest(Vec3::new(6.0, 0.0, 6.0), reach()).must().0;
    assert_eq!(mesh.poly_area(mud_poly), 2);
    // A hole that can't be walked: the path goes around it.
    let hole = Volume {
        to_local: Mat4::from_scale_rotation_translation(
            Vec3::new(4.0, 4.0, 4.0),
            glam::Quat::IDENTITY,
            Vec3::new(6.0, 0.0, 6.0),
        )
        .inverse(),
        area: NULL_AREA,
    };
    let src = Source {
        tris,
        volumes: vec![hole],
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    assert!(mesh.height_at(Vec3::new(6.0, 0.0, 6.0), 0.5).is_none());
    let path = mesh
        .find_path(Vec3::new(6.0, 0.0, 1.0), Vec3::new(6.0, 0.0, 11.0), reach())
        .must();
    assert!(path.complete);
    assert!(path.length() > 10.5, "around the hole: {}", path.length());
}

#[test]
fn navmeshes_are_read_back_as_they_were_written() {
    let mut tris = floor((0.0, 0.0), (10.0, 10.0), 0.0);
    tris.extend(cube(Vec3::new(4.0, 0.0, 4.0), Vec3::new(6.0, 2.0, 6.0)));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let link = OffMeshLink {
        start: Vec3::new(1.0, 0.0, 1.0),
        end: Vec3::new(1.0, 0.0, 8.0),
        bidirectional: true,
        cost: 2.0,
        owner: 3,
    };
    let mesh = NavMesh::bake(&src, settings(), vec![link], vec![0.0, 1.0]).must();
    let back = NavMesh::from_bytes(&mesh.to_bytes()).must();
    assert_eq!(back.poly_count(), mesh.poly_count());
    assert_eq!(back.offmesh_links(), mesh.offmesh_links());
    assert_eq!(back.to_bytes(), mesh.to_bytes());
    let (a, b) = (Vec3::new(2.0, 0.0, 2.0), Vec3::new(8.0, 0.0, 8.0));
    assert_eq!(back.find_path(a, b, reach()), mesh.find_path(a, b, reach()));
    assert!(NavMesh::from_bytes(b"UNAV").is_err());
    assert!(NavMesh::from_bytes(b"nope").is_err());
}

#[test]
fn tiles_baked_again_take_in_what_moved() {
    let tris = floor((0.0, 0.0), (12.0, 12.0), 0.0);
    let mut src = Source {
        tris,
        volumes: Vec::new(),
    };
    let mut mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    let a = Vec3::new(6.0, 0.0, 1.0);
    let b = Vec3::new(6.0, 0.0, 11.0);
    assert!((mesh.find_path(a, b, reach()).must().length() - 10.0).abs() < 0.05);
    // A crate dropped in the way, as an obstacle: the tiles under it baked again.
    let at = Vec3::new(6.0, 0.0, 6.0);
    let size = Vec3::new(3.0, 2.0, 1.0);
    src.volumes.push(Volume {
        to_local: Mat4::from_scale_rotation_translation(size, glam::Quat::IDENTITY, at).inverse(),
        area: NULL_AREA,
    });
    let tiles = mesh.tiles_in(at - size, at + size);
    mesh.rebake(&src, &tiles);
    let path = mesh.find_path(a, b, reach()).must();
    assert!(path.complete);
    assert!(path.length() > 10.3, "around the crate: {}", path.length());
}

#[test]
fn agents_walk_to_where_they_are_sent_and_stop() {
    let mut tris = floor((0.0, 0.0), (12.0, 12.0), 0.0);
    tris.extend(cube(Vec3::new(-1.0, 0.0, 5.5), Vec3::new(9.0, 2.0, 6.5)));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    let mut crowd = Crowd::new();
    let id = crowd.add(&mesh, Vec3::new(2.0, 0.0, 2.0), AgentParams::default());
    let goal = Vec3::new(2.0, 0.0, 10.0);
    crowd.set_destination(id, Some(goal));
    let mut t = 0.0;
    while t < 15.0 {
        crowd.update(&mesh, 1.0 / 60.0);
        t += 1.0 / 60.0;
        let a = crowd.get(id).must();
        // Never through the wall.
        assert!(
            !(a.pos.z > 5.5 - 0.3 && a.pos.z < 6.5 + 0.3 && a.pos.x < 9.0 + 0.3),
            "in the wall at {}",
            a.pos
        );
        if a.arrived {
            break;
        }
    }
    let a = crowd.get(id).must();
    assert!(a.arrived, "got there in {t} s: {}", a.pos);
    assert!(a.pos.distance(goal) < 0.2, "{}", a.pos);
    // 16.6 m at 3.5 m/s, with starting and stopping.
    assert!(t > 4.5 && t < 7.0, "{t}");
    crowd.update(&mesh, 1.0 / 60.0);
    let v = crowd.get(id).must().vel.length();
    assert!(v < 0.5, "{v}");
}

/// A chaser sent after a target that moves every frame, round a wall: it keeps up, never
/// cuts through the wall, and only searches for a path now and then (the corridor's end
/// follows the target).
#[test]
fn agents_chase_a_destination_that_moves_every_frame() {
    let mut tris = floor((0.0, 0.0), (12.0, 12.0), 0.0);
    tris.extend(cube(Vec3::new(-1.0, 0.0, 5.5), Vec3::new(9.0, 2.0, 6.5)));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    let mut crowd = Crowd::new();
    let id = crowd.add(&mesh, Vec3::new(1.0, 0.0, 1.0), AgentParams::default());
    let dt = 1.0 / 60.0;
    // The target walks at 2 m/s: along the bottom, up past the wall's end, back along the
    // top.
    let route = [
        Vec3::new(2.0, 0.0, 3.0),
        Vec3::new(10.5, 0.0, 3.0),
        Vec3::new(10.5, 0.0, 9.0),
        Vec3::new(1.5, 0.0, 9.0),
    ];
    let mut target = route[0];
    let mut leg = 1;
    let mut t = 0.0;
    while t < 20.0 {
        if leg < route.len() {
            let to = route[leg] - target;
            let step = 2.0 * dt;
            if to.length() <= step {
                target = route[leg];
                leg += 1;
            } else {
                target += to.normalize() * step;
            }
        }
        crowd.set_destination(id, Some(target));
        crowd.update(&mesh, dt);
        t += dt;
        let a = crowd.get(id).must();
        assert!(
            !(a.pos.z > 5.5 - 0.3 && a.pos.z < 6.5 + 0.3 && a.pos.x < 9.0 + 0.3),
            "in the wall at {} ({t} s)",
            a.pos
        );
    }
    let a = crowd.get(id).must();
    assert!(a.arrived && a.pos.distance(route[3]) < 0.3, "{}", a.pos);
    // 1200 frames: a search at the start and about one a second while it moves.
    assert!(crowd.searches < 30, "{} searches", crowd.searches);
    // Standing still at the destination set again: nothing to do.
    let before = crowd.searches;
    for _ in 0..30 {
        crowd.set_destination(id, Some(route[3]));
        crowd.update(&mesh, dt);
        assert!(crowd.get(id).must().arrived);
    }
    assert_eq!(crowd.searches, before);
}

#[test]
fn agents_coming_face_to_face_pass_each_other() {
    let src = Source {
        tris: floor((0.0, 0.0), (20.0, 4.0), 0.0),
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    let mut crowd = Crowd::new();
    let a = crowd.add(&mesh, Vec3::new(2.0, 0.0, 2.0), AgentParams::default());
    let b = crowd.add(&mesh, Vec3::new(18.0, 0.0, 2.0), AgentParams::default());
    crowd.set_destination(a, Some(Vec3::new(18.0, 0.0, 2.0)));
    crowd.set_destination(b, Some(Vec3::new(2.0, 0.0, 2.0)));
    let mut closest = f32::INFINITY;
    for _ in 0..60 * 12 {
        crowd.update(&mesh, 1.0 / 60.0);
        let (pa, pb) = (crowd.get(a).must().pos, crowd.get(b).must().pos);
        closest = closest.min(pa.distance(pb));
        if crowd.get(a).must().arrived && crowd.get(b).must().arrived {
            break;
        }
    }
    assert!(crowd.get(a).must().arrived && crowd.get(b).must().arrived);
    assert!(closest > 0.6, "they kept apart: {closest}");
}

#[test]
fn agents_cross_off_mesh_links() {
    let mut tris = floor((0.0, 0.0), (5.0, 5.0), 0.0);
    tris.extend(floor((7.0, 0.0), (12.0, 5.0), 1.0));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let jump = OffMeshLink {
        start: Vec3::new(4.4, 0.0, 2.5),
        end: Vec3::new(7.6, 1.0, 2.5),
        bidirectional: true,
        cost: 1.0,
        owner: 7,
    };
    let mesh = NavMesh::bake(&src, settings(), vec![jump], Vec::new()).must();
    let mut crowd = Crowd::new();
    let id = crowd.add(&mesh, Vec3::new(1.0, 0.0, 2.5), AgentParams::default());
    let goal = Vec3::new(11.0, 1.0, 2.5);
    crowd.set_destination(id, Some(goal));
    let mut jumped = false;
    for _ in 0..60 * 10 {
        crowd.update(&mesh, 1.0 / 60.0);
        let a = crowd.get(id).must();
        if let AgentState::OnLink { link, .. } = a.state {
            assert_eq!(link, 0);
            jumped = true;
        }
        if a.arrived && jumped {
            break;
        }
    }
    let a = crowd.get(id).must();
    assert!(jumped);
    assert!(a.arrived && a.pos.distance(goal) < 0.25, "{}", a.pos);
}

#[test]
fn random_points_are_on_the_mesh() {
    let mut tris = floor((0.0, 0.0), (10.0, 10.0), 0.0);
    tris.extend(cube(Vec3::new(4.0, 0.0, 4.0), Vec3::new(6.0, 2.0, 6.0)));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    let mut seed = 1u32;
    let mut rand = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    for _ in 0..100 {
        let p = mesh.random_point(None, &mut rand).must();
        assert!(mesh.height_at(p, 0.3).is_some(), "{p}");
        let c = Vec3::new(2.0, 0.0, 2.0);
        let q = mesh.random_point(Some((c, 1.5)), &mut rand).must();
        assert!(
            Vec2::new(q.x - c.x, q.z - c.z).length() <= 1.5 + 1e-3,
            "{q}"
        );
    }
    // The box's top is ground too, but not walked to from beside it: points round an agent
    // beside it are all on the floor.
    let tops = (0..400)
        .filter(|_| mesh.random_point(None, &mut rand).must().y > 1.0)
        .count();
    assert!(tops > 0, "the top is in the mesh");
    for _ in 0..400 {
        let q = mesh
            .random_point(Some((Vec3::new(5.0, 0.0, 3.0), 3.0)), &mut rand)
            .must();
        assert!(q.y < 0.5, "{q}");
    }
}

/// A small circle on a big floor (a few polygons, each far bigger than it): a point is
/// always found, in it, and spread over it.
#[test]
fn random_points_round_a_small_circle_are_always_found() {
    let src = Source {
        tris: floor((0.0, 0.0), (80.0, 80.0), 0.0),
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    let mut seed = 7u32;
    let mut rand = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    let c = Vec3::new(30.0, 0.0, 41.0);
    let mut sum = Vec2::ZERO;
    for _ in 0..2000 {
        let q = mesh.random_point(Some((c, 0.5)), &mut rand).must();
        let d = Vec2::new(q.x - c.x, q.z - c.z);
        assert!(d.length() <= 0.5 + 1e-3 && q.y.abs() < 0.3, "{q}");
        sum += d;
    }
    assert!((sum / 2000.0).length() < 0.05, "spread round it: {sum}");
}

use glam::Vec2;

#[test]
fn stairs_climb_and_bridges_cross_over_what_is_below() {
    // Lower floor 0..30 x 0..10. Stairs of 0.25 m steps up to a bridge 2.5 m high crossing
    // the floor along z at x 14..16, with stairs down on the other side.
    let mut tris = floor((0.0, 0.0), (30.0, 10.0), 0.0);
    let steps = 10;
    for k in 0..steps {
        let h = (k + 1) as f32 * 0.25;
        // Up from x = 4 to 14.
        tris.extend(cube(
            Vec3::new(4.0 + k as f32, 0.0, 4.0),
            Vec3::new(5.0 + k as f32, h, 6.0),
        ));
        // Down from x = 16 to 26.
        tris.extend(cube(
            Vec3::new(25.0 - k as f32, 0.0, 4.0),
            Vec3::new(26.0 - k as f32, h, 6.0),
        ));
    }
    // The bridge's deck, thin, from x 14 to 16 (between the stairs' tops).
    tris.extend(cube(Vec3::new(14.0, 2.4, 4.0), Vec3::new(16.0, 2.5, 6.0)));
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let mesh = NavMesh::bake(&src, settings(), Vec::new(), Vec::new()).must();
    polys_up(&mesh);
    // Under the bridge, the floor is walkable (2.4 m of room); on it too.
    assert!(mesh.height_at(Vec3::new(15.0, 0.0, 5.0), 0.3).is_some());
    let deck = mesh.height_at(Vec3::new(15.0, 2.5, 5.0), 0.3).must();
    assert!((deck - 2.5).abs() < 0.02, "{deck}");
    // On each step, its height (a polygon spans several steps: flat between its corners,
    // the ground under it isn't).
    for k in 0..steps {
        let h = (k + 1) as f32 * 0.25;
        let x = 4.5 + k as f32;
        let at = mesh.height_at(Vec3::new(x, h, 5.0), 0.3).must();
        assert!((at - h).abs() < 0.02, "step {k} at {at}, not {h}");
        let near = mesh.nearest(Vec3::new(x, h + 0.2, 5.0), reach()).must().1;
        assert!((near.y - h).abs() < 0.02, "{near}");
    }
    let under = mesh.height_at(Vec3::new(15.0, 0.1, 5.0), 0.3).must();
    assert!(under.abs() < 0.02, "{under}");
    // Over the bridge: from the floor by the first stairs, up, across and down.
    let path = mesh
        .find_path(Vec3::new(2.0, 0.0, 5.0), Vec3::new(28.0, 0.0, 5.0), reach())
        .must();
    assert!(path.complete);
    // Walking under is shorter (around the stairs' sides): both are fine, but the deck
    // and the floor are different polygons over the same spot.
    let on_deck = mesh.nearest(Vec3::new(15.0, 2.5, 5.0), reach()).must().0;
    let below = mesh.nearest(Vec3::new(15.0, 0.0, 5.0), reach()).must().0;
    assert_ne!(on_deck, below);
    // From the deck down to the floor under it: a real way round, down the stairs.
    let path = mesh
        .find_path(
            Vec3::new(15.0, 2.5, 5.0),
            Vec3::new(15.0, 0.0, 8.5),
            reach(),
        )
        .must();
    assert!(path.complete);
    assert!(
        path.length() > 10.0,
        "down the stairs, not through the deck: {}",
        path.length()
    );
}

#[test]
fn a_large_level_bakes_quickly() {
    // 120 × 120 m with 300 crates about.
    let mut tris = floor((0.0, 0.0), (120.0, 120.0), 0.0);
    let mut seed = 7u32;
    let mut rand = move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / (1u32 << 24) as f32
    };
    for _ in 0..300 {
        let p = Vec3::new(rand() * 116.0 + 2.0, 0.0, rand() * 116.0 + 2.0);
        let s = Vec3::new(0.5 + rand() * 3.0, 0.5 + rand() * 2.0, 0.5 + rand() * 3.0);
        tris.extend(cube(
            p - s * Vec3::new(0.5, 0.0, 0.5),
            p + s * Vec3::new(0.5, 1.0, 0.5),
        ));
    }
    let src = Source {
        tris,
        volumes: Vec::new(),
    };
    let t = std::time::Instant::now();
    let mesh = NavMesh::bake(&src, BakeSettings::default(), Vec::new(), Vec::new()).must();
    let baked = t.elapsed();
    polys_up(&mesh);
    let t = std::time::Instant::now();
    let mut found = 0;
    for k in 0..200 {
        let a = Vec3::new(
            (k * 37 % 110) as f32 + 5.0,
            0.0,
            (k * 53 % 110) as f32 + 5.0,
        );
        let b = Vec3::new(
            (k * 71 % 110) as f32 + 5.0,
            0.0,
            (k * 29 % 110) as f32 + 5.0,
        );
        if mesh.find_path(a, b, reach()).is_some_and(|p| p.complete) {
            found += 1;
        }
    }
    let paths = t.elapsed();
    eprintln!(
        "{} tiles, {} polygons: baked in {baked:?}; 200 paths in {paths:?} ({found} complete); {} KB",
        mesh.tile_count(),
        mesh.poly_count(),
        mesh.to_bytes().len() / 1024
    );
    assert!(found > 150, "{found}");
    assert!(baked.as_secs_f32() < 20.0);
}
