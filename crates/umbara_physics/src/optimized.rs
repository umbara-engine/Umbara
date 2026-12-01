//! The Optimized collider: a simplified shell around meshes (an entity's and its children's)
//! that covers them, never cutting into them.
//!
//! Each piece is the intersection of half-spaces, one along each of a set of directions, each
//! touching the points furthest that way: the six axes (so a body's bottom is its mesh's
//! lowest point, and it rests where the mesh would) and the rest spread evenly over the
//! sphere. More directions fit closer. Its corners make a convex hull. Several pieces come
//! from a coarse convex decomposition (V-HACD) of the meshes, each wrapped the same way.

use glam::{DVec3, Vec3};
use rapier3d::parry::transformation::vhacd::VHACDParameters;
use rapier3d::prelude::SharedShape;

use crate::{gv, rv};

/// The most pieces and faces it may have.
pub const MAX_PARTS: u32 = 16;
pub const MIN_FACES: u32 = 8;
pub const MAX_FACES: u32 = 128;

/// The directions a piece's faces look along: the six axes, then others spread evenly over
/// the sphere (a Fibonacci lattice), up to `faces` in all.
fn directions(faces: u32) -> Vec<DVec3> {
    let n = faces.clamp(MIN_FACES, MAX_FACES) as usize;
    let mut out = vec![
        DVec3::X,
        DVec3::NEG_X,
        DVec3::Y,
        DVec3::NEG_Y,
        DVec3::Z,
        DVec3::NEG_Z,
    ];
    let extra = n - out.len();
    let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    for i in 0..extra {
        let y = 1.0 - 2.0 * (i as f64 + 0.5) / extra as f64;
        let r = (1.0 - y * y).max(0.0).sqrt();
        let a = golden * i as f64;
        let d = DVec3::new(a.cos() * r, y, a.sin() * r);
        // Not again along an axis.
        if out.iter().all(|o| o.dot(d) < 0.995) {
            out.push(d);
        }
    }
    out
}

/// The corners of the convex piece around `points` with a face along each direction, each
/// touching the points: never smaller than they are. `margin` pushes every face out (for
/// points all on a plane, which have no inside).
fn corners(points: &[Vec3], faces: u32, margin: f64) -> Vec<Vec3> {
    if points.is_empty() {
        return Vec::new();
    }
    // About their middle, for precision.
    let mid = points.iter().fold(DVec3::ZERO, |a, p| a + p.as_dvec3()) / points.len() as f64;
    let local: Vec<DVec3> = points.iter().map(|p| p.as_dvec3() - mid).collect();
    let size = local
        .iter()
        .fold(0.0f64, |m, p| m.max(p.length()))
        .max(1e-6);
    let planes: Vec<(DVec3, f64)> = directions(faces)
        .into_iter()
        .map(|d| {
            let far = local.iter().fold(f64::MIN, |m, p| m.max(p.dot(d)));
            (d, far + margin)
        })
        .collect();
    let tolerance = size * 1e-6 + 1e-9;
    let mut out: Vec<Vec3> = Vec::new();
    let n = planes.len();
    for i in 0..n {
        for j in i + 1..n {
            let bc_ij = planes[i].0.cross(planes[j].0);
            if bc_ij.length_squared() < 1e-12 {
                continue;
            }
            for k in j + 1..n {
                let (a, da) = planes[i];
                let (b, db) = planes[j];
                let (c, dc) = planes[k];
                let det = a.dot(b.cross(c));
                if det.abs() < 1e-9 {
                    continue;
                }
                let x = (b.cross(c) * da + c.cross(a) * db + a.cross(b) * dc) / det;
                if planes.iter().all(|&(m, d)| m.dot(x) <= d + tolerance) {
                    let p = (x + mid).as_vec3();
                    if out
                        .iter()
                        .all(|q| q.distance_squared(p) > (tolerance * tolerance) as f32)
                    {
                        out.push(p);
                    }
                }
            }
        }
    }
    out
}

/// One piece around `points`, as a convex shape.
fn piece(points: &[Vec3], faces: u32) -> Option<SharedShape> {
    let hull = |margin: f64| {
        let c: Vec<_> = corners(points, faces, margin).into_iter().map(rv).collect();
        SharedShape::convex_hull(&c)
    };
    // Points with no inside (a plane, a line) get a little thickness.
    hull(0.0).or_else(|| hull(0.005))
}

/// The pieces' points: the meshes split into `parts` convex parts (V-HACD, coarse: a few
/// parts follow the big hollows only), or all of them as one.
fn pieces(points: &[Vec3], tris: &[[u32; 3]], parts: u32) -> Vec<Vec<Vec3>> {
    let parts = parts.clamp(1, MAX_PARTS);
    if parts == 1 || tris.is_empty() {
        return vec![points.to_vec()];
    }
    let params = VHACDParameters {
        max_convex_hulls: parts,
        resolution: 48,
        concavity: 0.02,
        ..Default::default()
    };
    let verts: Vec<_> = points.iter().map(|&p| rv(p)).collect();
    let shape = SharedShape::convex_decomposition_with_params(&verts, tris, &params);
    let out: Vec<Vec<Vec3>> = shape
        .as_compound()
        .map(|c| {
            c.shapes()
                .iter()
                .filter_map(|(pose, part)| {
                    let poly = part.as_convex_polyhedron()?;
                    Some(
                        poly.points()
                            .iter()
                            .map(|&p| gv(pose.transform_point(p)))
                            .collect(),
                    )
                })
                .filter(|v: &Vec<Vec3>| !v.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if out.is_empty() {
        vec![points.to_vec()]
    } else {
        out
    }
}

/// The Optimized shape around these points and triangles (the meshes, in the collider's
/// space): `parts` convex pieces of at most `faces` faces each.
pub fn shape(points: &[Vec3], tris: &[[u32; 3]], parts: u32, faces: u32) -> Option<SharedShape> {
    if points.len() < 2 {
        return None;
    }
    let mut out: Vec<SharedShape> = pieces(points, tris, parts)
        .iter()
        .filter_map(|p| piece(p, faces))
        .collect();
    match out.len() {
        0 => None,
        1 => out.pop(),
        _ => Some(SharedShape::compound(
            out.into_iter()
                .map(|s| (rapier3d::math::Pose::IDENTITY, s))
                .collect(),
        )),
    }
}

/// Its pieces as triangle meshes (for drawing it): their corners and triangles.
pub fn pieces_of(shape: &SharedShape) -> Vec<(Vec<Vec3>, Vec<[u32; 3]>)> {
    let one = |s: &SharedShape| {
        s.as_convex_polyhedron().map(|c| {
            let (v, i) = c.to_trimesh();
            (v.into_iter().map(gv).collect::<Vec<_>>(), i)
        })
    };
    match shape.as_compound() {
        Some(c) => c
            .shapes()
            .iter()
            .filter_map(|(pose, s)| {
                let (v, i) = one(s)?;
                let v = v
                    .into_iter()
                    .map(|p| gv(pose.transform_point(rv(p))))
                    .collect();
                Some((v, i))
            })
            .collect(),
        None => one(shape).into_iter().collect(),
    }
}
