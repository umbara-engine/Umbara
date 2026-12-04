//! Cloth: a mesh's vertices as particles held by its edges (stretch) and by the edges across
//! its folds (bending), falling, blown by the wind and pushed out of colliders, a small step
//! at a time (position-based dynamics). Vertices split at seams are one particle. Strands
//! (ribbons whose two sides are at the same points: triangles with two corners at one) are
//! chains of particles, bent across each point.

use std::collections::HashMap;

use glam::{Mat4, Vec3};
use umbara_assets::MeshData;
use umbara_scene::deform::ClothPins;

/// How a cloth moves (its component's values, with the world's gravity).
#[derive(Clone, Copy, Debug)]
pub struct ClothParams {
    /// How much its edges hold their length, and its folds their angle (0 to 1).
    pub stretch: f32,
    pub bend: f32,
    /// How quickly it settles (its speed lost a second, about).
    pub damping: f32,
    pub gravity: Vec3,
    /// The wind (meters a second), how much it gusts (0 to 1), and how much the air pushes.
    pub wind: Vec3,
    pub turbulence: f32,
    pub drag: f32,
    /// How far it keeps from colliders, and how much it holds where it touches (0 to 1).
    pub thickness: f32,
    pub friction: f32,
    pub substeps: u32,
}

/// Kilograms a square meter: a curtain's.
const DENSITY: f32 = 0.3;
/// The air's, kilograms a cubic meter.
const AIR: f32 = 1.2;
/// Kilograms a meter of strand (a lock's, as one strand stands for many).
const STRAND_DENSITY: f32 = 0.002;

/// A cloth as it moves: its particles in the world.
pub struct ClothSim {
    /// Where each particle is on the mesh (in its entity's space).
    rest: Vec<Vec3>,
    /// Where each is, and how fast it goes (world).
    pub x: Vec<Vec3>,
    v: Vec<Vec3>,
    /// One over each's mass; 0 for those held where the mesh puts them.
    w: Vec<f32>,
    stretch: Vec<(u32, u32, f32)>,
    bend: Vec<(u32, u32, f32)>,
    tris: Vec<[u32; 3]>,
    /// Each mesh vertex's particle.
    of_vertex: Vec<u32>,
    /// The particles on strands (the air holds them back as it does a thin thread).
    strand: Vec<bool>,
    /// Its entity's matrix at the last step (held particles go from there to the next).
    at: Mat4,
    time: f32,
}

impl ClothSim {
    /// The mesh as a cloth where `at` puts it, held by `pins` (`band`: how close to its top,
    /// as a part of its height, held vertices are for [`ClothPins::Top`]).
    pub fn new(mesh: &MeshData, at: Mat4, pins: ClothPins, band: f32) -> ClothSim {
        // One particle per place: vertices split at seams are welded.
        let (lo, hi) = mesh.positions.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p))),
        );
        let tolerance = ((hi - lo).max_element() * 1e-5).max(1e-7);
        let mut place: HashMap<(i64, i64, i64), u32> = HashMap::new();
        let mut rest = Vec::new();
        let mut first_vertex = Vec::new();
        let of_vertex: Vec<u32> = mesh
            .positions
            .iter()
            .enumerate()
            .map(|(v, p)| {
                let p = Vec3::from(*p);
                let c = (p / tolerance).round();
                *place
                    .entry((c.x as i64, c.y as i64, c.z as i64))
                    .or_insert_with(|| {
                        rest.push(p);
                        first_vertex.push(v);
                        (rest.len() - 1) as u32
                    })
            })
            .collect();
        let mut tris: Vec<[u32; 3]> = Vec::new();
        // Strands' segments: triangles with two corners at one particle.
        let mut lines: Vec<(u32, u32)> = Vec::new();
        for t in mesh.indices.as_chunks::<3>().0 {
            let p = |k: usize| of_vertex.get(t[k] as usize).copied();
            let (Some(a), Some(b), Some(c)) = (p(0), p(1), p(2)) else {
                continue;
            };
            if a != b && b != c && a != c {
                tris.push([a, b, c]);
            } else if let Some((x, y)) = [(a, b), (b, c), (a, c)].into_iter().find(|(x, y)| x != y)
            {
                lines.push((x.min(y), x.max(y)));
            }
        }
        lines.sort_unstable();
        lines.dedup();
        // Edges, and the two corners across each edge two triangles share (a fold).
        let mut across: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        for t in &tris {
            for k in 0..3 {
                let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                across.entry((a.min(b), a.max(b))).or_default().push(c);
            }
        }
        let length = |a: u32, b: u32| rest[a as usize].distance(rest[b as usize]);
        let mut edges: Vec<_> = across.iter().collect();
        edges.sort_by_key(|(k, _)| **k);
        let mut stretch: Vec<(u32, u32, f32)> = edges
            .iter()
            .map(|((a, b), _)| (*a, *b, length(*a, *b)))
            .collect();
        let mut bend: Vec<(u32, u32, f32)> = edges
            .iter()
            .filter_map(|(_, c)| match c.as_slice() {
                [c, d] if c != d => Some((*c, *d, length(*c, *d))),
                _ => None,
            })
            .collect();
        // Strands: each segment held, and each point between two bent across it.
        let mut chained: Vec<Vec<u32>> = vec![Vec::new(); rest.len()];
        for &(a, b) in &lines {
            if !across.contains_key(&(a, b)) {
                stretch.push((a, b, length(a, b)));
                chained[a as usize].push(b);
                chained[b as usize].push(a);
            }
        }
        for c in &chained {
            if let [a, b] = c.as_slice() {
                bend.push((*a, *b, length(*a, *b)));
            }
        }
        // Mass: a third of each triangle's area to each corner; a strand's points, half
        // of each segment's length.
        let mut mass = vec![0.0f32; rest.len()];
        for t in &tris {
            let p = |k: usize| rest[t[k] as usize];
            let area = (p(1) - p(0)).cross(p(2) - p(0)).length() * 0.5;
            for &i in t {
                mass[i as usize] += area * DENSITY / 3.0;
            }
        }
        let strand: Vec<bool> = chained.iter().map(|c| !c.is_empty()).collect();
        for &(a, b) in &lines {
            let m = length(a, b) * STRAND_DENSITY * 0.5;
            mass[a as usize] += m;
            mass[b as usize] += m;
        }
        let x: Vec<Vec3> = rest.iter().map(|p| at.transform_point3(*p)).collect();
        let top = x.iter().fold(f32::MIN, |m, p| m.max(p.y));
        let bottom = x.iter().fold(f32::MAX, |m, p| m.min(p.y));
        let held = |i: usize| match pins {
            ClothPins::None => false,
            ClothPins::Top => x[i].y >= top - (top - bottom) * band.max(0.0) - 1e-3,
            ClothPins::VertexColor => mesh.colors.get(first_vertex[i]).is_some_and(|c| c[0] < 0.5),
            ClothPins::Roots => mesh
                .uvs
                .get(first_vertex[i])
                .is_some_and(|uv| uv[1] <= 1e-4),
        };
        let w = (0..rest.len())
            .map(|i| {
                if held(i) {
                    0.0
                } else {
                    1.0 / mass[i].max(1e-6)
                }
            })
            .collect();
        ClothSim {
            v: vec![Vec3::ZERO; rest.len()],
            rest,
            x,
            w,
            stretch,
            bend,
            tris,
            of_vertex,
            strand,
            at,
            time: 0.0,
        }
    }

    pub fn particles(&self) -> usize {
        self.x.len()
    }

    /// Whether particle `i` is held where the mesh puts it.
    pub fn is_held(&self, i: usize) -> bool {
        self.w.get(i).is_some_and(|w| *w == 0.0)
    }

    /// The box its particles are in (world).
    pub fn bounds(&self) -> (Vec3, Vec3) {
        self.x.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(*p), hi.max(*p)),
        )
    }

    /// The fastest a particle goes (meters a second).
    pub fn top_speed(&self) -> f32 {
        self.v.iter().fold(0.0f32, |m, v| m.max(v.length()))
    }

    /// The wind at `p` at time `t`: gusting by `turbulence` around `wind`.
    fn wind_at(wind: Vec3, turbulence: f32, p: Vec3, t: f32) -> Vec3 {
        if wind == Vec3::ZERO {
            return wind;
        }
        let gust = (t * 1.7 + p.x * 0.9 + p.z * 0.6).sin() * 0.6
            + (t * 3.1 + p.y * 1.3 - p.x * 0.7).sin() * 0.4;
        let side = (t * 2.3 + p.z * 1.1 + p.y * 0.5).sin();
        let across = wind.cross(Vec3::Y).normalize_or_zero() * wind.length();
        wind * (1.0 + turbulence * gust) + across * (turbulence * 0.35 * side)
    }

    /// One step of `dt` seconds, its entity's matrix now `at`: the held particles go there
    /// (a step at a time), the rest fall, are blown and are held by the cloth's edges and
    /// folds; `collide` pushes a particle out of what it's in (where it goes, and the
    /// surface's normal there).
    pub fn step(
        &mut self,
        dt: f32,
        at: Mat4,
        p: &ClothParams,
        collide: &mut dyn FnMut(Vec3) -> Option<(Vec3, Vec3)>,
    ) {
        let n = p.substeps.clamp(1, 64);
        let h = dt.max(1e-5) / n as f32;
        // The air's push, once a step: each triangle's, on its corners.
        let mut push = vec![Vec3::ZERO; self.x.len()];
        if p.drag > 0.0 {
            for t in &self.tris {
                let [a, b, c] = t.map(|i| i as usize);
                let cross = (self.x[b] - self.x[a]).cross(self.x[c] - self.x[a]);
                let area = cross.length() * 0.5;
                if area < 1e-9 {
                    continue;
                }
                let normal = cross / (area * 2.0);
                let centre = (self.x[a] + self.x[b] + self.x[c]) / 3.0;
                let v = (self.v[a] + self.v[b] + self.v[c]) / 3.0;
                let air = Self::wind_at(p.wind, p.turbulence, centre, self.time) - v;
                let along = air.dot(normal);
                let f = normal * (0.5 * AIR * p.drag * along * along.abs() * area);
                for i in [a, b, c] {
                    push[i] += f / 3.0;
                }
            }
        }
        // Strands: dragged towards the wind's speed.
        if p.drag > 0.0 {
            for (i, push) in push.iter_mut().enumerate() {
                if self.strand[i] && self.w[i] > 0.0 {
                    let air = Self::wind_at(p.wind, p.turbulence, self.x[i], self.time) - self.v[i];
                    *push += air * (p.drag * 3.0 / self.w[i]);
                }
            }
        }
        let from = self.at;
        let mut prev = self.x.clone();
        for s in 0..n {
            let t = (s + 1) as f32 / n as f32;
            for i in 0..self.x.len() {
                prev[i] = self.x[i];
                if self.w[i] == 0.0 {
                    let r = self.rest[i];
                    self.x[i] = from.transform_point3(r).lerp(at.transform_point3(r), t);
                } else {
                    self.v[i] += (p.gravity + push[i] * self.w[i]) * h;
                    self.x[i] += self.v[i] * h;
                }
            }
            Self::hold(
                &mut self.x,
                &self.w,
                &self.stretch,
                p.stretch.clamp(0.0, 1.0),
            );
            Self::hold(
                &mut self.x,
                &self.w,
                &self.bend,
                p.bend.clamp(0.0, 1.0) * 0.5,
            );
            for ((x, w), before) in self.x.iter_mut().zip(&self.w).zip(&prev) {
                if *w == 0.0 {
                    continue;
                }
                if let Some((to, normal)) = collide(*x) {
                    // Where it touches, it holds some of its slide.
                    let moved = to - *before;
                    let slide = moved - normal * moved.dot(normal);
                    *x = to - slide * p.friction.clamp(0.0, 1.0);
                }
            }
            let keep = (-p.damping.max(0.0) * h).exp();
            for ((v, x), before) in self.v.iter_mut().zip(&self.x).zip(&prev) {
                *v = (*x - *before) / h * keep;
            }
        }
        self.at = at;
        self.time += dt;
    }

    /// Each pair back toward its length (`k` of the way), the lighter moving more.
    fn hold(x: &mut [Vec3], w: &[f32], pairs: &[(u32, u32, f32)], k: f32) {
        if k <= 0.0 {
            return;
        }
        for &(a, b, length) in pairs {
            let (a, b) = (a as usize, b as usize);
            let sum = w[a] + w[b];
            if sum == 0.0 {
                continue;
            }
            let d = x[b] - x[a];
            let now = d.length();
            if now < 1e-9 {
                continue;
            }
            let fix = d * ((now - length) / (now * sum) * k);
            x[a] += fix * w[a];
            x[b] -= fix * w[b];
        }
    }

    /// The mesh's vertices where the particles `x` are, and its normals, in the space
    /// `to_local` takes the world to.
    pub fn pose(&self, x: &[Vec3], to_local: Mat4) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
        let mut normals = vec![Vec3::ZERO; x.len()];
        for t in &self.tris {
            let [a, b, c] = t.map(|i| i as usize);
            let n = (x[b] - x[a]).cross(x[c] - x[a]);
            for i in [a, b, c] {
                normals[i] += n;
            }
        }
        let turn = to_local.inverse().transpose();
        let positions = self
            .of_vertex
            .iter()
            .map(|&i| to_local.transform_point3(x[i as usize]).to_array())
            .collect();
        let normals = self
            .of_vertex
            .iter()
            .map(|&i| {
                turn.transform_vector3(normals[i as usize])
                    .normalize_or(Vec3::Y)
                    .to_array()
            })
            .collect();
        (positions, normals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> ClothParams {
        ClothParams {
            stretch: 1.0,
            bend: 0.2,
            damping: 1.0,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            wind: Vec3::ZERO,
            turbulence: 0.0,
            drag: 0.3,
            thickness: 0.02,
            friction: 0.3,
            substeps: 10,
        }
    }

    /// The built-in plane (10 meters, 10 cells a side), its far edge held by its colour.
    fn sheet() -> MeshData {
        let Some(plane) = umbara_assets::mesh::builtin("plane") else {
            unreachable!()
        };
        let mut mesh = (*plane).clone();
        mesh.colors = mesh
            .positions
            .iter()
            .map(|p| if p[2] < -4.9 { [0.0; 4] } else { [1.0; 4] })
            .collect();
        mesh
    }

    /// A sheet held by one edge swings down and hangs under it, its edges as long as they
    /// were; the held edge stays.
    #[test]
    fn a_held_sheet_falls_and_hangs() {
        let mesh = sheet();
        let mut sim = ClothSim::new(&mesh, Mat4::IDENTITY, ClothPins::VertexColor, 0.0);
        assert_eq!(sim.particles(), 121);
        assert_eq!((0..121).filter(|&i| sim.is_held(i)).count(), 11);
        for _ in 0..480 {
            sim.step(1.0 / 60.0, Mat4::IDENTITY, &params(), &mut |_| None);
        }
        let (lo, hi) = sim.bounds();
        assert!(hi.y < 0.01 && lo.y < -9.0, "it hangs: {lo} {hi}");
        assert!(hi.z - lo.z < 1.5, "straight down: {lo} {hi}");
        for &(a, b, length) in &sim.stretch {
            let now = sim.x[a as usize].distance(sim.x[b as usize]);
            assert!((now - length).abs() < length * 0.1, "{now} {length}");
        }
        assert!(sim.top_speed() < 1.0, "settling");
        let (positions, normals) = sim.pose(&sim.x, Mat4::IDENTITY);
        assert_eq!(positions.len(), mesh.positions.len());
        assert_eq!(positions[0], [-5.0, 0.0, -5.0], "held");
        assert!(normals.iter().all(|n| Vec3::from(*n).is_normalized()));
    }

    /// The held particles go where the entity takes them; the rest follow.
    #[test]
    fn held_particles_follow_their_entity() {
        let mesh = sheet();
        let mut sim = ClothSim::new(&mesh, Mat4::IDENTITY, ClothPins::VertexColor, 0.0);
        // Three meters along X over a second, then still.
        for i in 0..480 {
            let to = Mat4::from_translation(Vec3::new(3.0 * (i as f32 / 60.0).min(1.0), 0.0, 0.0));
            sim.step(1.0 / 60.0, to, &params(), &mut |_| None);
        }
        assert!(sim.x[0].abs_diff_eq(Vec3::new(-2.0, 0.0, -5.0), 1e-4));
        let (lo, hi) = sim.bounds();
        assert!(lo.x > -2.5 && hi.x < 8.5, "{lo} {hi}");
    }

    /// Strands (ribbons whose two sides share their points) hang from their roots, each
    /// segment as long as it was.
    #[test]
    fn strands_hang_from_their_roots() {
        let strands = umbara_assets::hair::Strands {
            strands: (0..3)
                .map(|k| {
                    (0..6)
                        .map(|i| [k as f32 * 0.1, 0.0, i as f32 * 0.05])
                        .collect()
                })
                .collect(),
            colors: Vec::new(),
        };
        let mesh = strands.ribbons();
        let mut sim = ClothSim::new(&mesh, Mat4::IDENTITY, ClothPins::Roots, 0.0);
        assert_eq!(sim.particles(), 18);
        assert_eq!(sim.stretch.len(), 15);
        assert_eq!(sim.bend.len(), 12);
        assert_eq!((0..18).filter(|&i| sim.is_held(i)).count(), 3);
        for _ in 0..240 {
            sim.step(1.0 / 60.0, Mat4::IDENTITY, &params(), &mut |_| None);
        }
        let (lo, hi) = sim.bounds();
        assert!(lo.y < -0.2 && hi.y < 0.01, "hanging: {lo} {hi}");
        for &(a, b, length) in &sim.stretch {
            let now = sim.x[a as usize].distance(sim.x[b as usize]);
            assert!((now - length).abs() < length * 0.05, "{now} {length}");
        }
        let (positions, _) = sim.pose(&sim.x, Mat4::IDENTITY);
        assert_eq!(
            positions[0], positions[1],
            "both sides of a ribbon at its point"
        );
    }

    /// The top of a hanging sheet holds it by default; the wind blows the rest along.
    #[test]
    fn the_wind_blows_a_hanging_sheet() {
        let mesh = sheet();
        // Stood up: its far edge on top.
        let at = Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let mut sim = ClothSim::new(&mesh, at, ClothPins::Top, 0.02);
        assert_eq!((0..121).filter(|&i| sim.is_held(i)).count(), 11);
        let mut p = params();
        p.wind = Vec3::new(0.0, 0.0, 8.0);
        p.turbulence = 0.5;
        for _ in 0..240 {
            sim.step(1.0 / 60.0, at, &p, &mut |_| None);
        }
        let mean = sim.x.iter().map(|x| x.z).sum::<f32>() / sim.particles() as f32;
        assert!(mean > 1.0, "blown along: {mean}");
    }

    /// A falling sheet lands on what's under it and rests there.
    #[test]
    fn a_sheet_lands_on_what_it_meets() {
        let mesh = sheet();
        let at = Mat4::from_translation(Vec3::new(0.0, 1.0, 0.0));
        let mut sim = ClothSim::new(&mesh, at, ClothPins::None, 0.0);
        let thickness = params().thickness;
        let mut floor =
            |p: Vec3| (p.y < thickness).then(|| (Vec3::new(p.x, thickness, p.z), Vec3::Y));
        for _ in 0..120 {
            sim.step(1.0 / 60.0, at, &params(), &mut floor);
        }
        let (lo, hi) = sim.bounds();
        assert!(
            lo.y > thickness - 1e-3 && hi.y < 0.1,
            "on the floor: {lo} {hi}"
        );
    }
}
