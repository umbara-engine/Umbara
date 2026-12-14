//! Modelling from code: primitives with parameters, surfaces made from shapes (extruded,
//! turned on a lathe, lofted through rings, swept along a path), and changes to a mesh (moved,
//! merged, its normals worked out by angle, its texture coordinates projected or unwrapped,
//! painted). What scripts' `Mesh.box`, `Mesh.sweep`… run; tools can call it too.
//!
//! Conventions: counter-clockwise triangles face out; texture coordinates have v = 0 at the
//! image's top. Primitives' coordinates span 0 to 1 per face (as the built-in meshes'); the
//! surfaces made from shapes count meters (a texture repeats every meter), for tiling
//! materials along a road or a wall.

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec2, Vec3};

use crate::MeshData;

/// Vertices and triangles under construction.
#[derive(Default)]
struct Builder {
    p: Vec<Vec3>,
    n: Vec<Vec3>,
    uv: Vec<Vec2>,
    idx: Vec<u32>,
}

impl Builder {
    fn vertex(&mut self, p: Vec3, n: Vec3, uv: Vec2) -> u32 {
        self.p.push(p);
        self.n.push(n);
        self.uv.push(uv);
        self.p.len() as u32 - 1
    }

    fn tri(&mut self, a: u32, b: u32, c: u32) {
        self.idx.extend([a, b, c]);
    }

    /// Four corners counter-clockwise from the front.
    fn quad(&mut self, a: u32, b: u32, c: u32, d: u32) {
        self.idx.extend([a, b, c, a, c, d]);
    }

    fn finish(self) -> MeshData {
        MeshData::new(
            self.p.iter().map(|v| v.to_array()).collect(),
            Some(self.n.iter().map(|v| v.to_array()).collect()),
            Some(self.uv.iter().map(|v| v.to_array()).collect()),
            self.idx,
        )
    }
}

/// The mesh again, its tangents and bounds worked out from its vertices (kept: colours, the
/// second texture coordinates where there's one per vertex).
pub fn rebuilt(mesh: MeshData) -> MeshData {
    let colors = mesh.colors;
    let uvs1 = mesh.uvs1;
    MeshData::new(
        mesh.positions,
        Some(mesh.normals),
        Some(mesh.uvs),
        mesh.indices,
    )
    .with_colors(Some(colors))
    .with_uv1(Some(uvs1))
}

// ---- Primitives ----

/// Where a rounded box's grid lines fall along one axis of half size `h`, rounded by `r` in
/// `segments` steps (each step an equal angle): the flat middle's two ends, and the rounding.
fn box_knots(h: f32, r: f32, segments: u32) -> Vec<f32> {
    if r <= 0.0 || segments == 0 {
        return vec![-h, h];
    }
    let inner = h - r;
    let mut out = Vec::new();
    for k in (0..=segments).rev() {
        let t = (std::f32::consts::FRAC_PI_4 * k as f32 / segments as f32).tan();
        out.push(-inner - r * t);
    }
    for k in 0..=segments {
        let t = (std::f32::consts::FRAC_PI_4 * k as f32 / segments as f32).tan();
        out.push(inner + r * t);
    }
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    out
}

/// A box of `size`, centred, its edges rounded by `bevel` (at most half its smallest side) in
/// `segments` steps (none: sharp). Each face has its texture's 0 to 1.
pub fn cuboid(size: Vec3, bevel: f32, segments: u32) -> MeshData {
    let h = (size * 0.5).abs();
    // max then min: a NaN size or bevel (from a script) is no bevel, not a panic.
    let r = bevel.max(0.0).min(h.min_element());
    let segments = if r > 0.0 { segments.max(1) } else { 0 };
    let mut b = Builder::default();
    // Each face: its normal and two axes with u × v = n, so its corners go counter-clockwise.
    for (n, u, v) in [
        (Vec3::X, Vec3::NEG_Z, Vec3::Y),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::X, Vec3::NEG_Z),
        (Vec3::NEG_Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
    ] {
        let half = |axis: Vec3| (axis.abs() * h).element_sum();
        let (hu, hv, hn) = (half(u), half(v), half(n));
        let (ku, kv) = (box_knots(hu, r, segments), box_knots(hv, r, segments));
        let base = b.p.len() as u32;
        for &y in &kv {
            for &x in &ku {
                let q = u * x + v * y + n * hn;
                let inner = q.clamp(-(h - Vec3::splat(r)), h - Vec3::splat(r));
                let d = q - inner;
                let normal = if r > 0.0 { d.normalize_or(n) } else { n };
                let p = if r > 0.0 { inner + normal * r } else { q };
                let uv = Vec2::new(
                    (x + hu) / (2.0 * hu).max(1e-6),
                    (hv - y) / (2.0 * hv).max(1e-6),
                );
                b.vertex(p, normal, uv);
            }
        }
        let row = ku.len() as u32;
        for j in 0..kv.len() as u32 - 1 {
            for i in 0..row - 1 {
                let a = base + j * row + i;
                b.quad(a, a + 1, a + 1 + row, a + row);
            }
        }
    }
    b.finish()
}

/// A flat rectangle on y = 0 facing up, `size` across x and z, centred, in `cells` squares
/// each way.
pub fn plane(size: Vec2, cells: [u32; 2]) -> MeshData {
    let (cx, cz) = (cells[0].max(1), cells[1].max(1));
    let mut b = Builder::default();
    for z in 0..=cz {
        for x in 0..=cx {
            let (u, v) = (x as f32 / cx as f32, z as f32 / cz as f32);
            let p = Vec3::new((u - 0.5) * size.x, 0.0, (v - 0.5) * size.y);
            b.vertex(p, Vec3::Y, Vec2::new(u, v));
        }
    }
    let row = cx + 1;
    for z in 0..cz {
        for x in 0..cx {
            let a = z * row + x;
            b.quad(a, a + row, a + row + 1, a + 1);
        }
    }
    b.finish()
}

/// A sphere of `radius`, centred: `segments` around, `rings` from pole to pole.
pub fn sphere(radius: f32, segments: u32, rings: u32) -> MeshData {
    let (segments, rings) = (segments.max(3), rings.max(2));
    let mut b = Builder::default();
    for r in 0..=rings {
        let v = r as f32 / rings as f32;
        let theta = v * std::f32::consts::PI;
        for s in 0..=segments {
            let u = s as f32 / segments as f32;
            let phi = u * std::f32::consts::TAU;
            let n = Vec3::new(
                theta.sin() * phi.cos(),
                theta.cos(),
                -theta.sin() * phi.sin(),
            );
            b.vertex(n * radius, n, Vec2::new(u, v));
        }
    }
    let row = segments + 1;
    for r in 0..rings {
        for s in 0..segments {
            let a = r * row + s;
            let c = a + row;
            b.tri(a, c, a + 1);
            b.tri(a + 1, c, c + 1);
        }
    }
    b.finish()
}

/// A cylinder (or a cone, or a cone cut short) standing on y = 0, `height` tall: `bottom` and
/// `top` its radii, `segments` round, its ends closed with `caps`.
pub fn cylinder(bottom: f32, top: f32, height: f32, segments: u32, caps: bool) -> MeshData {
    let segments = segments.max(3);
    let mut b = Builder::default();
    // The side's normal leans by the slope.
    let slope = (bottom - top) / height.max(1e-6);
    for (y, r, v) in [(height, top, 0.0), (0.0, bottom, 1.0)] {
        for s in 0..=segments {
            let u = s as f32 / segments as f32;
            let phi = u * std::f32::consts::TAU;
            let dir = Vec3::new(phi.cos(), 0.0, -phi.sin());
            let n = (dir + Vec3::Y * slope).normalize();
            b.vertex(dir * r + Vec3::Y * y, n, Vec2::new(u, v));
        }
    }
    let row = segments + 1;
    for s in 0..segments {
        let (a, c) = (s, s + row);
        b.quad(a, c, c + 1, a + 1);
    }
    if caps {
        for (y, r, up) in [(height, top, true), (0.0, bottom, false)] {
            if r <= 0.0 {
                continue;
            }
            let n = if up { Vec3::Y } else { Vec3::NEG_Y };
            let centre = b.vertex(Vec3::Y * y, n, Vec2::splat(0.5));
            for s in 0..=segments {
                let phi = s as f32 / segments as f32 * std::f32::consts::TAU;
                let (x, z) = (phi.cos(), -phi.sin());
                let uv = Vec2::new(0.5 + x * 0.5, 0.5 + if up { z } else { -z } * 0.5);
                b.vertex(Vec3::new(x * r, y, z * r), n, uv);
            }
            for s in 0..segments {
                let (a, c) = (centre + 1 + s, centre + 2 + s);
                if up {
                    b.tri(centre, a, c);
                } else {
                    b.tri(centre, c, a);
                }
            }
        }
    }
    b.finish()
}

/// A ring round the y axis: `radius` to the tube's middle, the tube `tube` thick (its radius),
/// `segments` round the ring and `sides` round the tube.
pub fn torus(radius: f32, tube: f32, segments: u32, sides: u32) -> MeshData {
    let (segments, sides) = (segments.max(3), sides.max(3));
    let mut b = Builder::default();
    for s in 0..=segments {
        let u = s as f32 / segments as f32;
        let phi = u * std::f32::consts::TAU;
        let dir = Vec3::new(phi.cos(), 0.0, -phi.sin());
        for k in 0..=sides {
            let v = k as f32 / sides as f32;
            let theta = v * std::f32::consts::TAU;
            let n = dir * theta.cos() + Vec3::Y * theta.sin();
            b.vertex(dir * radius + n * tube, n, Vec2::new(u, v));
        }
    }
    let row = sides + 1;
    for s in 0..segments {
        for k in 0..sides {
            let a = s * row + k;
            let c = a + row;
            b.quad(a, c, c + 1, a + 1);
        }
    }
    b.finish()
}

// ---- Shapes made into surfaces ----

/// Twice the signed area of a polygon: positive when its corners go counter-clockwise.
fn signed_area(points: &[Vec2]) -> f32 {
    let n = points.len();
    (0..n)
        .map(|i| points[i].perp_dot(points[(i + 1) % n]))
        .sum()
}

/// A simple polygon's triangles (ear clipping), as indices into `points`, counter-clockwise
/// whichever way the polygon goes. Corners in a line and repeated ones are fine; holes aren't.
pub fn triangulate(points: &[Vec2]) -> Vec<[u32; 3]> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let mut ring: Vec<usize> = (0..n).collect();
    if signed_area(points) < 0.0 {
        ring.reverse();
    }
    let inside = |p: Vec2, a: Vec2, b: Vec2, c: Vec2| {
        let d1 = (b - a).perp_dot(p - a);
        let d2 = (c - b).perp_dot(p - b);
        let d3 = (a - c).perp_dot(p - c);
        d1 >= -1e-9 && d2 >= -1e-9 && d3 >= -1e-9
    };
    let mut out = Vec::with_capacity(n - 2);
    let mut guard = 0;
    while ring.len() > 3 && guard < n * n {
        guard += 1;
        let m = ring.len();
        let mut clipped = false;
        for i in 0..m {
            let (ia, ib, ic) = (ring[(i + m - 1) % m], ring[i], ring[(i + 1) % m]);
            let (a, b, c) = (points[ia], points[ib], points[ic]);
            let turn = (b - a).perp_dot(c - b);
            if turn <= 1e-12 {
                // Flat or reflex: a flat corner goes at once (it adds nothing).
                if turn.abs() <= 1e-12 {
                    ring.remove(i);
                    clipped = true;
                    break;
                }
                continue;
            }
            let blocked = ring.iter().any(|&o| {
                o != ia && o != ib && o != ic && {
                    let p = points[o];
                    p != a && p != b && p != c && inside(p, a, b, c)
                }
            });
            if !blocked {
                out.push([ia as u32, ib as u32, ic as u32]);
                ring.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Not simple (it crosses itself): what's left as a fan.
            break;
        }
    }
    for k in 1..ring.len().saturating_sub(1) {
        out.push([ring[0] as u32, ring[k] as u32, ring[k + 1] as u32]);
    }
    out
}

/// What [`loft`] does with its rings.
#[derive(Clone, Copy, Debug, Default)]
pub struct LoftOptions {
    /// Each ring goes round (its last point joins its first).
    pub closed: bool,
    /// The path goes round (its last ring joins its first).
    pub looped: bool,
    /// The first and last rings closed with flat ends (closed rings, a path that doesn't go
    /// round).
    pub caps: bool,
    /// The surface faces the other way.
    pub flip: bool,
    /// Normals smooth where faces meet at less than this many degrees (and sharp elsewhere).
    pub smooth_angle: f32,
}

/// A surface through rings of points (each the same count): ring i's point j joined to its
/// neighbours and to ring i+1's point j. It faces to the left of the way a ring's points go,
/// seen looking from ring to ring (a ring going right faces up). Texture coordinates in meters:
/// u along the rings, v along the path.
pub fn loft(rings: &[Vec<Vec3>], o: LoftOptions) -> MeshData {
    let count = rings.first().map_or(0, Vec::len);
    if rings.len() < 2 || count < 2 || rings.iter().any(|r| r.len() != count) {
        return MeshData::default();
    }
    let mut rows: Vec<Vec<Vec3>> = rings.to_vec();
    if o.looped {
        rows.push(rings[0].clone());
    }
    if o.closed {
        for r in &mut rows {
            r.push(r[0]);
        }
    }
    let cols = rows[0].len();
    let mut b = Builder::default();
    // v: the distance along the path, averaged across the ring.
    let mut v = vec![0.0f32; rows.len()];
    for i in 1..rows.len() {
        let d: f32 = (0..cols)
            .map(|j| rows[i][j].distance(rows[i - 1][j]))
            .sum::<f32>()
            / cols as f32;
        v[i] = v[i - 1] + d;
    }
    for (i, row) in rows.iter().enumerate() {
        let mut u = 0.0;
        for (j, &p) in row.iter().enumerate() {
            if j > 0 {
                u += p.distance(row[j - 1]);
            }
            b.vertex(p, Vec3::ZERO, Vec2::new(u, v[i]));
        }
    }
    let cols32 = cols as u32;
    for i in 0..rows.len() as u32 - 1 {
        for j in 0..cols32 - 1 {
            let a = i * cols32 + j;
            let (b1, c, d) = (a + 1, a + 1 + cols32, a + cols32);
            if o.flip {
                b.quad(a, d, c, b1);
            } else {
                b.quad(a, b1, c, d);
            }
        }
    }
    let mut mesh = b.finish();
    if o.caps && o.closed && !o.looped {
        let first = &rings[0];
        let last = &rings[rings.len() - 1];
        let toward = centroid(last) - centroid(first);
        mesh = MeshData::merged(&[
            (&mesh, Mat4::IDENTITY),
            (&cap(first, -toward), Mat4::IDENTITY),
            (&cap(last, toward), Mat4::IDENTITY),
        ]);
    }
    normals_by_angle(&mesh, o.smooth_angle)
}

fn centroid(points: &[Vec3]) -> Vec3 {
    points.iter().copied().sum::<Vec3>() / points.len().max(1) as f32
}

/// A flat end over a ring of points, facing `out` (as near as the ring allows).
fn cap(ring: &[Vec3], out: Vec3) -> MeshData {
    // The ring's plane (Newell's method), turned to face out.
    let mut n = Vec3::ZERO;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        n += Vec3::new(
            (a.y - b.y) * (a.z + b.z),
            (a.z - b.z) * (a.x + b.x),
            (a.x - b.x) * (a.y + b.y),
        );
    }
    let mut n = n.normalize_or(out.normalize_or(Vec3::Y));
    if n.dot(out) < 0.0 {
        n = -n;
    }
    let t = n.any_orthonormal_vector();
    let s = n.cross(t);
    let flat: Vec<Vec2> = ring.iter().map(|p| Vec2::new(p.dot(t), p.dot(s))).collect();
    let mut b = Builder::default();
    for (p, f) in ring.iter().zip(&flat) {
        b.vertex(*p, n, Vec2::new(f.x, -f.y));
    }
    // (t, s, n) is right-handed: counter-clockwise in (t, s) faces n.
    for [x, y, z] in triangulate(&flat) {
        b.tri(x, y, z);
    }
    b.finish()
}

/// A shape (x across, y up) pushed back `depth` along -z from z = 0, closed at both ends with
/// `caps`, its edges rounded by `bevel` in `segments` steps. Whichever way its corners go, it
/// faces out.
pub fn extrude(shape: &[Vec2], depth: f32, bevel: f32, segments: u32, caps: bool) -> MeshData {
    if shape.len() < 3 {
        return MeshData::default();
    }
    let mut shape = shape.to_vec();
    if signed_area(&shape) < 0.0 {
        shape.reverse();
    }
    let bevel = bevel.max(0.0).min(depth.abs() * 0.5);
    // Steps of the rounding: (how far in, how far back), from the front face to the back.
    let mut steps: Vec<(f32, f32)> = Vec::new();
    if bevel > 0.0 && segments > 0 {
        for k in 0..=segments {
            let a = std::f32::consts::FRAC_PI_2 * k as f32 / segments as f32;
            steps.push((bevel * (1.0 - a.sin()), bevel * (1.0 - a.cos())));
        }
        for k in (0..=segments).rev() {
            let a = std::f32::consts::FRAC_PI_2 * k as f32 / segments as f32;
            steps.push((bevel * (1.0 - a.sin()), depth - bevel * (1.0 - a.cos())));
        }
    } else {
        steps = vec![(0.0, 0.0), (0.0, depth)];
    }
    let rings: Vec<Vec<Vec3>> = steps
        .iter()
        .map(|&(inset, back)| {
            offset(&shape, -inset)
                .into_iter()
                .map(|p| Vec3::new(p.x, p.y, -back))
                .collect()
        })
        .collect();
    // Counter-clockwise from the front, pushed back: a ring going counter-clockwise has the
    // outside on its right, seen from front to back, so the loft is turned round.
    let mut mesh = loft(
        &rings,
        LoftOptions {
            closed: true,
            flip: true,
            smooth_angle: if bevel > 0.0 { 50.0 } else { 0.0 },
            ..LoftOptions::default()
        },
    );
    if caps {
        let front = &rings[0];
        let back = &rings[rings.len() - 1];
        mesh = MeshData::merged(&[
            (&mesh, Mat4::IDENTITY),
            (&cap(front, Vec3::Z), Mat4::IDENTITY),
            (&cap(back, Vec3::NEG_Z), Mat4::IDENTITY),
        ]);
    }
    rebuilt(mesh)
}

/// A counter-clockwise polygon moved out by `d` (in, when negative), each corner along its
/// edges' bisector (mitred, at most four times `d` from where it was).
fn offset(points: &[Vec2], d: f32) -> Vec<Vec2> {
    if d == 0.0 {
        return points.to_vec();
    }
    let n = points.len();
    (0..n)
        .map(|i| {
            let (a, b, c) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            // Outward normals of the two edges (right of travel for counter-clockwise).
            let n1 = (b - a).normalize_or_zero().perp() * -1.0;
            let n2 = (c - b).normalize_or_zero().perp() * -1.0;
            let m = (n1 + n2).normalize_or(n1);
            let k = m.dot(n1).max(0.25);
            b + m * (d / k)
        })
        .collect()
}

/// A profile (x out from the y axis, y up) turned round the y axis by `degrees` (360: all the
/// way) in `segments` steps. It faces out where the profile goes up, like a vase's outline
/// drawn from its foot.
pub fn lathe(profile: &[Vec2], segments: u32, degrees: f32, smooth_angle: f32) -> MeshData {
    let segments = segments.max(1);
    let full = degrees.abs() >= 359.99;
    let steps = if full { segments } else { segments + 1 };
    let rings: Vec<Vec<Vec3>> = (0..steps)
        .map(|s| {
            let a = (degrees * s as f32 / segments as f32).to_radians();
            let q = Quat::from_rotation_y(a);
            profile
                .iter()
                .map(|p| q * Vec3::new(p.x, p.y, 0.0))
                .collect()
        })
        .collect();
    // The profile's points are the rings' columns: transposed, so u runs round and v up.
    let cols: Vec<Vec<Vec3>> = (0..profile.len())
        .map(|j| rings.iter().map(|r| r[j]).collect())
        .collect();
    loft(
        &cols,
        LoftOptions {
            closed: full,
            smooth_angle,
            ..LoftOptions::default()
        },
    )
}

/// How [`sweep`] lays its profile along the path.
#[derive(Clone, Debug, Default)]
pub struct SweepOptions {
    /// Each point's up (the profile's y): a loop's points up towards its middle. Missing: the
    /// first point's up is `up`, then carried along without twisting.
    pub ups: Option<Vec<Vec3>>,
    pub up: Option<Vec3>,
    /// Each point's turn about the path (degrees, clockwise looking along it: a bank).
    pub rolls: Option<Vec<f32>>,
    /// Each point's size for the profile.
    pub scales: Option<Vec<f32>>,
    /// The profile goes round (a tube); otherwise it's a strip (a road, a wall's face).
    pub closed: bool,
    /// The path goes round (a ring road).
    pub looped: bool,
    pub caps: bool,
    pub flip: bool,
    pub smooth_angle: f32,
}

/// Each point of a path with its frame: forward, up and right (the profile's x).
pub fn path_frames(path: &[Vec3], o: &SweepOptions) -> Vec<(Vec3, Vec3, Vec3)> {
    let n = path.len();
    let forward = |i: usize| -> Vec3 {
        let (prev, next) = if o.looped {
            (path[(i + n - 1) % n], path[(i + 1) % n])
        } else {
            (path[i.saturating_sub(1)], path[(i + 1).min(n - 1)])
        };
        (next - prev).normalize_or(Vec3::NEG_Z)
    };
    let mut out = Vec::with_capacity(n);
    let mut up = o.up.unwrap_or(Vec3::Y);
    for i in 0..n {
        let f = forward(i);
        let mut u = match &o.ups {
            Some(ups) => ups.get(i).copied().unwrap_or(up),
            None if i == 0 => up,
            None => {
                // Rotation-minimising: the last up reflected twice (double reflection).
                let (p0, p1) = (path[i - 1], path[i]);
                let t0 = forward(i - 1);
                let v1 = p1 - p0;
                let c1 = v1.length_squared();
                if c1 < 1e-12 {
                    up
                } else {
                    let r = up - v1 * (2.0 / c1 * v1.dot(up));
                    let tl = t0 - v1 * (2.0 / c1 * v1.dot(t0));
                    let v2 = f - tl;
                    let c2 = v2.length_squared();
                    if c2 < 1e-12 {
                        r
                    } else {
                        r - v2 * (2.0 / c2 * v2.dot(r))
                    }
                }
            }
        };
        u = (u - f * u.dot(f)).normalize_or(f.any_orthonormal_vector());
        up = u;
        if let Some(roll) = o.rolls.as_ref().and_then(|r| r.get(i)) {
            u = Quat::from_axis_angle(f, roll.to_radians()) * u;
        }
        let right = f.cross(u);
        out.push((f, u, right));
    }
    out
}

/// A profile (x right, y up) carried along a path: a road, a rail, a pipe, a loop's track.
/// An open profile faces to its left (one drawn from left to right faces up); a closed one
/// faces out. Texture coordinates in meters: u across the profile, v along the path.
pub fn sweep(profile: &[Vec2], path: &[Vec3], o: &SweepOptions) -> MeshData {
    if profile.len() < 2 || path.len() < 2 {
        return MeshData::default();
    }
    let mut profile = profile.to_vec();
    // Closed and counter-clockwise faces in: turned round to face out.
    let flip = o.flip;
    if o.closed && signed_area(&profile) > 0.0 {
        profile.reverse();
    }
    let frames = path_frames(path, o);
    let rings: Vec<Vec<Vec3>> = frames
        .iter()
        .enumerate()
        .map(|(i, &(_, up, right))| {
            let s = o
                .scales
                .as_ref()
                .and_then(|s| s.get(i))
                .copied()
                .unwrap_or(1.0);
            profile
                .iter()
                .map(|p| path[i] + (right * p.x + up * p.y) * s)
                .collect()
        })
        .collect();
    loft(
        &rings,
        LoftOptions {
            closed: o.closed,
            looped: o.looped,
            caps: o.caps,
            flip,
            smooth_angle: o.smooth_angle,
        },
    )
}

// ---- Changes to a mesh ----

/// The mesh moved, turned and scaled by `m` (a mirroring one turns its triangles round).
pub fn transformed(mesh: &MeshData, m: Mat4) -> MeshData {
    rebuilt(MeshData::merged(&[(mesh, m)]))
}

/// The mesh with its normals worked out again: smooth where faces meet at less than `degrees`
/// (and across a vertex's copies at one place), sharp elsewhere (0: every face flat). Vertices
/// are split where a corner needs a normal of its own.
pub fn normals_by_angle(mesh: &MeshData, degrees: f32) -> MeshData {
    let tris: Vec<[u32; 3]> = mesh.indices.as_chunks::<3>().0.to_vec();
    let pos = |i: u32| Vec3::from(mesh.positions[i as usize]);
    let faces: Vec<Vec3> = tris
        .iter()
        .map(|t| {
            (pos(t[1]) - pos(t[0]))
                .cross(pos(t[2]) - pos(t[0]))
                .normalize_or_zero()
        })
        .collect();
    // Each face weighs by its angle at the corner: a quad's two triangles count as one face.
    let angle = |f: usize, c: usize| {
        let t = tris[f];
        let p = pos(t[c]);
        (pos(t[(c + 1) % 3]) - p).angle_between(pos(t[(c + 2) % 3]) - p)
    };
    let cos = degrees.clamp(0.0, 180.0).to_radians().cos();
    // The corners at each place (vertices welded by position).
    let key = |p: Vec3| {
        let q = (p * 1e4).round();
        (q.x as i64, q.y as i64, q.z as i64)
    };
    let mut at: HashMap<(i64, i64, i64), Vec<(usize, usize)>> = HashMap::new();
    for (f, t) in tris.iter().enumerate() {
        for (c, &i) in t.iter().enumerate() {
            at.entry(key(pos(i))).or_default().push((f, c));
        }
    }
    let mut out = MeshData {
        indices: Vec::with_capacity(mesh.indices.len()),
        ..MeshData::default()
    };
    let mut made: HashMap<(u32, [i32; 3]), u32> = HashMap::new();
    for (f, t) in tris.iter().enumerate() {
        let own = faces[f];
        for &i in t {
            let mut n = Vec3::ZERO;
            if degrees > 0.0 {
                for &(g, c) in &at[&key(pos(i))] {
                    if g == f || own.dot(faces[g]) >= cos - 1e-6 {
                        n += faces[g] * angle(g, c);
                    }
                }
            }
            let n = n.normalize_or(own.normalize_or(Vec3::Y));
            let q = (n * 1000.0).round();
            let k = (i, [q.x as i32, q.y as i32, q.z as i32]);
            let v = *made.entry(k).or_insert_with(|| {
                let v = out.positions.len() as u32;
                let i = i as usize;
                out.positions.push(mesh.positions[i]);
                out.normals.push(n.to_array());
                out.uvs.push(mesh.uvs.get(i).copied().unwrap_or_default());
                if !mesh.colors.is_empty() {
                    out.colors.push(mesh.color(i));
                }
                if !mesh.uvs1.is_empty() {
                    out.uvs1.push(mesh.uv1(i));
                }
                v
            });
            out.indices.push(v);
        }
    }
    rebuilt(out)
}

/// The mesh facing the other way: its triangles turned round, its normals reversed.
pub fn flipped(mesh: &MeshData) -> MeshData {
    let mut out = mesh.clone();
    for t in out.indices.as_chunks_mut::<3>().0 {
        t.swap(1, 2);
    }
    for n in &mut out.normals {
        *n = (-Vec3::from(*n)).to_array();
    }
    rebuilt(out)
}

/// Every vertex the colour `rgba` (linear).
pub fn painted(mesh: &MeshData, rgba: [f32; 4]) -> MeshData {
    let mut out = mesh.clone();
    out.colors = vec![rgba; out.positions.len()];
    out
}

/// How [`project_uvs`] lays texture coordinates on a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection {
    /// Flat along an axis (0 x, 1 y, 2 z): a floor's from above.
    Planar(usize),
    /// Each face from the axis it faces most (a box's six sides): walls, rocks, blocks.
    Box,
    /// Round the y axis (u once round, v up in meters): a column, a tyre's tread.
    Cylindrical,
    /// Round the origin (u round, v from top to bottom): a planet.
    Spherical,
}

/// The mesh with texture coordinates (`set` 0 the first, 1 the second) laid on by
/// `projection` in the space `space` maps it into (its inverse places the projector), then
/// scaled by `scale` (meters a tile for box and planar) and moved by `offset`. Vertices split
/// where faces need coordinates of their own (a box's edges, the seam of a round one).
pub fn project_uvs(
    mesh: &MeshData,
    projection: Projection,
    space: Mat4,
    scale: Vec2,
    offset: Vec2,
    set: usize,
) -> MeshData {
    let tris: Vec<[u32; 3]> = mesh.indices.as_chunks::<3>().0.to_vec();
    let local = |i: u32| space.transform_point3(Vec3::from(mesh.positions[i as usize]));
    let scale = Vec2::new(
        if scale.x.abs() < 1e-9 { 1.0 } else { scale.x },
        if scale.y.abs() < 1e-9 { 1.0 } else { scale.y },
    );
    let mut out = MeshData {
        indices: Vec::with_capacity(mesh.indices.len()),
        ..MeshData::default()
    };
    let mut made: HashMap<(u32, [i32; 2]), u32> = HashMap::new();
    for t in &tris {
        let ps = t.map(local);
        let uvs: [Vec2; 3] = match projection {
            Projection::Planar(axis) => ps.map(|p| match axis {
                0 => Vec2::new(-p.z, -p.y),
                2 => Vec2::new(p.x, -p.y),
                _ => Vec2::new(p.x, p.z),
            }),
            Projection::Box => {
                let n = (ps[1] - ps[0]).cross(ps[2] - ps[0]);
                let a = n.abs();
                let face = if a.x >= a.y && a.x >= a.z {
                    if n.x >= 0.0 { 0 } else { 3 }
                } else if a.y >= a.z {
                    if n.y >= 0.0 { 4 } else { 1 }
                } else if n.z >= 0.0 {
                    2
                } else {
                    5
                };
                // 0 +x, 3 -x, 4 +y, 1 -y, 2 +z, 5 -z.
                ps.map(|p| match face {
                    0 => Vec2::new(-p.z, -p.y),
                    3 => Vec2::new(p.z, -p.y),
                    4 => Vec2::new(p.x, p.z),
                    1 => Vec2::new(p.x, -p.z),
                    2 => Vec2::new(p.x, -p.y),
                    _ => Vec2::new(-p.x, -p.y),
                })
            }
            Projection::Cylindrical => {
                let mut u = ps.map(|p| p.x.atan2(p.z) / std::f32::consts::TAU + 0.5);
                fix_seam(&mut u);
                [0, 1, 2].map(|k| Vec2::new(u[k], -ps[k].y))
            }
            Projection::Spherical => {
                let mut u = ps.map(|p| p.x.atan2(p.z) / std::f32::consts::TAU + 0.5);
                fix_seam(&mut u);
                [0, 1, 2].map(|k| {
                    let d = ps[k].normalize_or(Vec3::Y);
                    Vec2::new(u[k], d.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI)
                })
            }
        };
        for (k, &i) in t.iter().enumerate() {
            let uv = uvs[k] / scale + offset;
            let q = (uv * 1e4).round();
            let v = *made
                .entry((i, [q.x as i32, q.y as i32]))
                .or_insert_with(|| {
                    let v = out.positions.len() as u32;
                    let i = i as usize;
                    out.positions.push(mesh.positions[i]);
                    out.normals
                        .push(mesh.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]));
                    let first = mesh.uvs.get(i).copied().unwrap_or_default();
                    if set == 0 {
                        out.uvs.push(uv.to_array());
                    } else {
                        out.uvs.push(first);
                    }
                    if set == 1 || !mesh.uvs1.is_empty() {
                        out.uvs1
                            .push(if set == 1 { uv.to_array() } else { mesh.uv1(i) });
                    }
                    if !mesh.colors.is_empty() {
                        out.colors.push(mesh.color(i));
                    }
                    v
                });
            out.indices.push(v);
        }
    }
    rebuilt(out)
}

/// A triangle's coordinates round a seam (0 and 1 the same place) made to agree: those near 0
/// moved past 1 when the others are near 1.
fn fix_seam(u: &mut [f32; 3]) {
    let max = u.iter().copied().fold(f32::MIN, f32::max);
    for x in u.iter_mut() {
        if max - *x > 0.5 {
            *x += 1.0;
        }
    }
}

/// The mesh's texture coordinates (`set` 0 or 1) scaled, turned by `degrees` (about 0, 0) and
/// moved.
pub fn transform_uvs(
    mesh: &MeshData,
    set: usize,
    scale: Vec2,
    degrees: f32,
    offset: Vec2,
) -> MeshData {
    let (s, c) = degrees.to_radians().sin_cos();
    let f = |uv: [f32; 2]| {
        let p = Vec2::from(uv) * scale;
        (Vec2::new(p.x * c - p.y * s, p.x * s + p.y * c) + offset).to_array()
    };
    let mut out = mesh.clone();
    if set == 0 {
        out.uvs = out.uvs.into_iter().map(f).collect();
    } else {
        out.uvs1 = (0..out.positions.len()).map(|i| f(mesh.uv1(i))).collect();
    }
    rebuilt(out)
}

/// The mesh with a second set of texture coordinates for its lightmap, made now (charts of
/// faces turned about the same way, packed into the square) even if it had one.
pub fn unwrap_lightmap(mesh: &MeshData) -> MeshData {
    let mut m = mesh.clone();
    m.uvs1.clear();
    rebuilt(crate::lightmap::unwrap(&m))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area_normal(m: &MeshData) -> Vec3 {
        m.triangles()
            .map(|[a, b, c]| (b - a).cross(c - a) * 0.5)
            .sum()
    }

    /// Every triangle faces away from the centre: a closed solid's are all outward.
    fn faces_out(m: &MeshData, centre: Vec3) -> bool {
        m.triangles().all(|[a, b, c]| {
            let n = (b - a).cross(c - a);
            n.length_squared() < 1e-12 || n.dot((a + b + c) / 3.0 - centre) > -1e-5
        })
    }

    fn volume(m: &MeshData) -> f32 {
        m.triangles().map(|[a, b, c]| a.dot(b.cross(c)) / 6.0).sum()
    }

    #[test]
    fn a_box_is_its_size_and_faces_out() {
        let m = cuboid(Vec3::new(2.0, 1.0, 4.0), 0.0, 0);
        assert_eq!(m.positions.len(), 24);
        assert_eq!(m.indices.len(), 36);
        assert!((m.max - Vec3::new(1.0, 0.5, 2.0)).length() < 1e-5);
        assert!(faces_out(&m, Vec3::ZERO));
        assert!((volume(&m) - 8.0).abs() < 1e-4);
    }

    #[test]
    fn a_rounded_box_keeps_its_size_and_is_smooth() {
        let m = cuboid(Vec3::new(2.0, 2.0, 2.0), 0.25, 3);
        assert!((m.max - Vec3::ONE).length() < 1e-4, "{:?}", m.max);
        assert!(faces_out(&m, Vec3::ZERO));
        // Rounder than a box, smaller than it: about 8 - the cut corners and edges.
        let v = volume(&m);
        assert!(v < 7.7 && v > 7.6, "{v}");
        // Every vertex is on the rounded surface, its normal pointing from the inner box.
        for (p, n) in m.positions.iter().zip(&m.normals) {
            let p = Vec3::from(*p);
            let inner = p.clamp(Vec3::splat(-0.75), Vec3::splat(0.75));
            assert!(((p - inner).length() - 0.25).abs() < 1e-4);
            assert!(Vec3::from(*n).dot((p - inner).normalize()) > 0.999);
        }
    }

    #[test]
    fn sphere_cylinder_and_torus_face_out() {
        let s = sphere(2.0, 16, 8);
        assert!(faces_out(&s, Vec3::ZERO));
        assert!((s.max.y - 2.0).abs() < 1e-5);
        let c = cylinder(1.0, 0.5, 2.0, 12, true);
        assert!(faces_out(&c, Vec3::new(0.0, 1.0, 0.0)));
        assert!((c.min.y).abs() < 1e-5 && (c.max.y - 2.0).abs() < 1e-5);
        // A cone: no top cap.
        let cone = cylinder(1.0, 0.0, 1.0, 8, true);
        assert!(volume(&cone) > 0.3);
        let t = torus(2.0, 0.5, 16, 8);
        assert!((t.max.x - 2.5).abs() < 1e-3);
        assert!((t.max.y - 0.5).abs() < 1e-3);
        let p = plane(Vec2::new(4.0, 2.0), [2, 1]);
        assert!(area_normal(&p).normalize().dot(Vec3::Y) > 0.999);
        assert!((area_normal(&p).length() - 8.0).abs() < 1e-4);
    }

    #[test]
    fn polygons_triangulate_concave_and_either_way() {
        // An L: six corners, four triangles, its area 3.
        let l = [
            Vec2::new(0.0, 0.0),
            Vec2::new(2.0, 0.0),
            Vec2::new(2.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 2.0),
            Vec2::new(0.0, 2.0),
        ];
        for pts in [l.to_vec(), l.iter().rev().copied().collect()] {
            let tris = triangulate(&pts);
            assert_eq!(tris.len(), 4);
            let area: f32 = tris
                .iter()
                .map(|t| {
                    let [a, b, c] = t.map(|i| pts[i as usize]);
                    (b - a).perp_dot(c - a) * 0.5
                })
                .sum();
            assert!((area - 3.0).abs() < 1e-5, "{area}");
        }
    }

    #[test]
    fn extrusions_are_closed_and_face_out() {
        let square = [
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(-1.0, 1.0),
        ];
        let m = extrude(&square, 3.0, 0.0, 0, true);
        assert!(faces_out(&m, Vec3::new(0.0, 0.0, -1.5)));
        assert!((volume(&m) - 12.0).abs() < 1e-3, "{}", volume(&m));
        // Clockwise, it still faces out; bevelled, it's a little smaller.
        let cw: Vec<Vec2> = square.iter().rev().copied().collect();
        let b = extrude(&cw, 3.0, 0.2, 2, true);
        assert!(faces_out(&b, Vec3::new(0.0, 0.0, -1.5)));
        let v = volume(&b);
        assert!(v < 12.0 && v > 11.0, "{v}");
        assert!((b.max.x - 1.0).abs() < 1e-4 && (b.min.z + 3.0).abs() < 1e-4);
    }

    #[test]
    fn a_lathe_turns_a_profile_round() {
        // A cylinder's side, drawn up: faces out.
        let m = lathe(&[Vec2::new(1.0, 0.0), Vec2::new(1.0, 2.0)], 24, 360.0, 60.0);
        assert!(faces_out(&m, Vec3::new(0.0, 1.0, 0.0)));
        assert!((m.max.x - 1.0).abs() < 1e-4 && (m.min.x + 1.0).abs() < 1e-3);
        // Smooth all round: the seam's copies share a normal.
        for (p, n) in m.positions.iter().zip(&m.normals) {
            let d = Vec3::new(p[0], 0.0, p[2]).normalize();
            assert!(Vec3::from(*n).dot(d) > 0.99);
        }
    }

    #[test]
    fn a_road_swept_along_a_curve_faces_up_and_counts_meters() {
        let road = [Vec2::new(-4.0, 0.0), Vec2::new(4.0, 0.0)];
        let path: Vec<Vec3> = (0..=8)
            .map(|i| {
                let a = (i as f32 / 8.0 * 90.0).to_radians();
                Vec3::new(20.0 - 20.0 * a.cos(), 0.0, -20.0 * a.sin())
            })
            .collect();
        let m = sweep(&road, &path, &SweepOptions::default());
        assert!(area_normal(&m).normalize().dot(Vec3::Y) > 0.999);
        // v along the path: a quarter of a circle of 20 m, about 31 m.
        let v = m.uvs.iter().map(|u| u[1]).fold(0.0, f32::max);
        assert!((v - 31.4).abs() < 0.3, "{v}");
        let u = m.uvs.iter().map(|u| u[0]).fold(0.0, f32::max);
        assert!((u - 8.0).abs() < 1e-3);
    }

    #[test]
    fn a_loop_keeps_its_up_towards_its_middle() {
        // A vertical circle of radius 10 round (0, 10, 0), the car driving on its inside:
        // carried without twisting, its up stays towards the middle.
        let circle = |drift: f32| -> Vec<Vec3> {
            (0..=32)
                .map(|i| {
                    let a = (i as f32 / 32.0) * std::f32::consts::TAU;
                    Vec3::new(i as f32 * drift, 10.0 - 10.0 * a.cos(), -10.0 * a.sin())
                })
                .collect()
        };
        let path = circle(0.0);
        let frames = path_frames(&path, &SweepOptions::default());
        for (i, (_, up, _)) in frames.iter().enumerate() {
            let centre = Vec3::new(0.0, 10.0, 0.0);
            assert!(up.dot((centre - path[i]).normalize()) > 0.99, "{i}: {up}");
        }
        // Drifting sideways (so it comes out beside where it went in) it would twist a little:
        // ups given keep it true.
        let path = circle(0.1);
        let ups: Vec<Vec3> = path
            .iter()
            .map(|p| Vec3::new(0.0, 10.0 - p.y, -p.z))
            .collect();
        let o = SweepOptions {
            ups: Some(ups),
            ..SweepOptions::default()
        };
        let frames = path_frames(&path, &o);
        for (i, (_, up, _)) in frames.iter().enumerate() {
            let centre = Vec3::new(path[i].x, 10.0, 0.0);
            assert!(up.dot((centre - path[i]).normalize()) > 0.995, "{i}: {up}");
        }
        let road = [Vec2::new(-3.0, 0.0), Vec2::new(3.0, 0.0)];
        let m = sweep(&road, &path, &o);
        for (p, n) in m.positions.iter().zip(&m.normals) {
            let p = Vec3::from(*p);
            let towards = Vec3::new(0.0, 10.0 - p.y, -p.z).normalize();
            assert!(Vec3::from(*n).dot(towards) > 0.95);
        }
    }

    #[test]
    fn a_bank_rolls_the_profile() {
        let road = [Vec2::new(-2.0, 0.0), Vec2::new(2.0, 0.0)];
        let path = [Vec3::ZERO, Vec3::new(0.0, 0.0, -10.0)];
        let o = SweepOptions {
            rolls: Some(vec![30.0, 30.0]),
            ..SweepOptions::default()
        };
        let m = sweep(&road, &path, &o);
        // Rolled clockwise looking along -z: the right side (+x) goes down.
        let right = m.positions.iter().find(|p| p[0] > 1.0).copied();
        assert!(right.is_some_and(|p| p[1] < -0.9), "{right:?}");
    }

    #[test]
    fn a_closed_sweep_is_a_capped_tube() {
        let circle: Vec<Vec2> = (0..12)
            .map(|i| {
                let a = i as f32 / 12.0 * std::f32::consts::TAU;
                Vec2::new(a.cos(), a.sin())
            })
            .collect();
        let path = [Vec3::ZERO, Vec3::new(0.0, 0.0, -5.0)];
        let m = sweep(
            &circle,
            &path,
            &SweepOptions {
                closed: true,
                caps: true,
                smooth_angle: 45.0,
                ..SweepOptions::default()
            },
        );
        assert!(faces_out(&m, Vec3::new(0.0, 0.0, -2.5)));
        let v = volume(&m);
        assert!((v - 5.0 * 3.0).abs() < 0.6, "{v}");
    }

    #[test]
    fn normals_by_angle_split_sharp_edges_only() {
        let smooth = normals_by_angle(&cuboid(Vec3::ONE, 0.0, 0), 180.0);
        // Each face keeps its vertices (their UVs differ), but a corner's copies share a
        // normal, pointing out of the corner.
        assert_eq!(smooth.positions.len(), 24);
        for (p, n) in smooth.positions.iter().zip(&smooth.normals) {
            assert!(Vec3::from(*n).dot(Vec3::from(*p).normalize()) > 0.95);
        }
        let flat = normals_by_angle(&smooth, 30.0);
        assert_eq!(flat.positions.len(), 24);
        assert!(faces_out(&flat, Vec3::ZERO));
        for n in &flat.normals {
            assert!(n.iter().filter(|c| c.abs() > 0.99).count() == 1);
        }
    }

    #[test]
    fn transforms_mirror_and_flip() {
        let m = cuboid(Vec3::ONE, 0.0, 0);
        let moved = transformed(&m, Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)));
        assert!((moved.min.x - 4.5).abs() < 1e-5);
        let mirrored = transformed(&m, Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)));
        assert!(faces_out(&mirrored, Vec3::ZERO));
        let inside = flipped(&m);
        assert!(volume(&inside) < 0.0);
        assert!(Vec3::from(inside.normals[0]).dot(Vec3::from(m.normals[0])) < -0.99);
    }

    #[test]
    fn box_projection_tiles_by_meters_on_every_face() {
        let m = cuboid(Vec3::new(4.0, 2.0, 6.0), 0.0, 0);
        let p = project_uvs(
            &m,
            Projection::Box,
            Mat4::IDENTITY,
            Vec2::splat(2.0),
            Vec2::ZERO,
            0,
        );
        // Each face spans its size in meters over 2 m a tile.
        for t in p.indices.as_chunks::<3>().0 {
            let uv = t.map(|i| Vec2::from(p.uvs[i as usize]));
            let span = (uv[0] - uv[1]).abs().max((uv[1] - uv[2]).abs());
            assert!(span.max_element() <= 3.0 + 1e-4);
        }
        let us: Vec<f32> = p.uvs.iter().map(|u| u[0]).collect();
        let range = us.iter().copied().fold(f32::MIN, f32::max)
            - us.iter().copied().fold(f32::MAX, f32::min);
        assert!((range - 3.0).abs() < 1e-4, "{range}");
        // The second set, the first left alone.
        let second = project_uvs(
            &m,
            Projection::Planar(1),
            Mat4::IDENTITY,
            Vec2::ONE,
            Vec2::ZERO,
            1,
        );
        assert_eq!(second.uvs1.len(), second.positions.len());
        assert!(second.uvs.iter().all(|u| (0.0..=1.0).contains(&u[0])));
    }

    #[test]
    fn round_projections_mend_their_seam() {
        let c = cylinder(1.0, 1.0, 2.0, 16, false);
        let p = project_uvs(
            &c,
            Projection::Cylindrical,
            Mat4::IDENTITY,
            Vec2::ONE,
            Vec2::ZERO,
            0,
        );
        for t in p.indices.as_chunks::<3>().0 {
            let u = t.map(|i| p.uvs[i as usize][0]);
            let span = u.iter().copied().fold(f32::MIN, f32::max)
                - u.iter().copied().fold(f32::MAX, f32::min);
            assert!(span < 0.2, "{u:?}");
        }
        let s = project_uvs(
            &sphere(1.0, 12, 6),
            Projection::Spherical,
            Mat4::IDENTITY,
            Vec2::ONE,
            Vec2::ZERO,
            0,
        );
        assert!(s.uvs.iter().all(|u| (0.0..=1.01).contains(&u[1])));
    }

    #[test]
    fn uv_transforms_and_lightmap_unwrap() {
        let m = plane(Vec2::new(2.0, 2.0), [1, 1]);
        let t = transform_uvs(&m, 0, Vec2::splat(2.0), 90.0, Vec2::new(1.0, 0.0));
        // (1, 0) scaled to (2, 0), turned a quarter to (0, 2), moved to (1, 2).
        let i = m.uvs.iter().position(|u| *u == [1.0, 0.0]).unwrap_or(0);
        assert!((Vec2::from(t.uvs[i]) - Vec2::new(1.0, 2.0)).length() < 1e-5);
        let u = unwrap_lightmap(&cuboid(Vec3::ONE, 0.1, 2));
        assert_eq!(u.uvs1.len(), u.positions.len());
        assert!(
            u.uvs1
                .iter()
                .all(|p| p.iter().all(|c| (0.0..=1.0).contains(c)))
        );
        let painted = painted(&m, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(painted.colors.len(), m.positions.len());
        // Kept through what changes the mesh after.
        let moved = transformed(&painted, Mat4::from_translation(Vec3::X));
        assert_eq!(moved.colors[0], [1.0, 0.0, 0.0, 1.0]);
        let smooth = normals_by_angle(&moved, 30.0);
        assert_eq!(smooth.colors.len(), smooth.positions.len());
    }
}
