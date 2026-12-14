//! Splines: smooth curves through points (Catmull-Rom), in their entity's space. A road, a
//! fence, a rail, a path for cars or cameras to follow. Sampled evenly by distance, each
//! sample with a frame (forward, right, up: upright, leaning by the points' tilt) for what's
//! laid along it ([`SplineMesh`], see `umbara_runtime::splines`) and for scripts.

use std::cell::RefCell;
use std::rc::Rc;

use bevy_reflect::Reflect;
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::components::{EntityId, MeshRef};

/// A point a spline passes through.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct SplinePoint {
    pub position: Vec3,
    /// How much it leans here, in degrees (a banked turn), turning about where it goes.
    pub tilt: f32,
    /// How wide what's laid along it is here (1: as set).
    pub width: f32,
}

impl Default for SplinePoint {
    fn default() -> Self {
        SplinePoint {
            position: Vec3::ZERO,
            tilt: 0.0,
            width: 1.0,
        }
    }
}

/// How a spline goes from point to point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum SplineMode {
    /// A smooth curve through every point.
    #[default]
    Smooth,
    /// Straight from point to point.
    Linear,
}

/// A curve through points, in its entity's space.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Spline {
    pub points: Vec<SplinePoint>,
    /// From the last point back to the first (a circuit).
    pub closed: bool,
    pub mode: SplineMode,
}

impl Default for Spline {
    fn default() -> Self {
        let at = |z: f32| SplinePoint {
            position: Vec3::new(0.0, 0.0, z),
            ..SplinePoint::default()
        };
        Spline {
            points: vec![at(0.0), at(5.0), at(10.0)],
            closed: false,
            mode: SplineMode::Smooth,
        }
    }
}

/// What's laid along a spline on the same entity, drawn by its Mesh Renderer (and its
/// Collider's mesh, if it has one).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum SplineShape {
    /// A flat strip (a road, a path), as wide as `width`.
    #[default]
    Road,
    /// A mesh bent along it, repeated (a fence, a barrier, a kerb, rails).
    Mesh,
}

/// A mesh made along the spline on the same entity: a road, or a mesh repeated and bent.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct SplineMesh {
    pub enabled: bool,
    pub shape: SplineShape,
    /// Road: meters across (each point's width scales it).
    pub width: f32,
    /// Mesh: what's repeated. Its length goes along the spline (its Z axis), its X across.
    pub mesh: MeshRef,
    /// Mesh: meters left between one copy and the next.
    pub spacing: f32,
    /// Mesh: copies stretched a little so a whole number of them fills the length.
    pub stretch: bool,
    /// How finely the curve is followed: meters between cross-sections.
    pub resolution: f32,
    /// Road: meters along per repeat of its texture.
    pub uv_length: f32,
}

impl Default for SplineMesh {
    fn default() -> Self {
        SplineMesh {
            enabled: true,
            shape: SplineShape::Road,
            width: 4.0,
            mesh: MeshRef::default(),
            spacing: 0.0,
            stretch: true,
            resolution: 1.0,
            uv_length: 4.0,
        }
    }
}

/// The mesh a [`SplineMesh`] makes, by the name renderers and colliders find it under.
pub fn mesh_name(entity: EntityId) -> String {
    format!("gen:spline:{}", entity.0)
}

/// The mesh `e`'s renderer draws: its spline mesh's, if it has one on.
pub fn renderer_mesh(scene: &crate::Scene, e: hecs::Entity) -> Option<String> {
    scene
        .get_ref::<SplineMesh>(e)
        .filter(|s| s.enabled)
        .map(|_| mesh_name(scene.id(e)))
}

/// A place along a spline: where, which way it goes, and how wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplineFrame {
    pub position: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub width: f32,
    /// How far along the spline, in meters.
    pub distance: f32,
}

/// A spline followed closely: positions every so often, with how far along each is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sampled {
    points: Vec<(Vec3, f32, f32, f32)>,
    /// A sphere round each run of [`CHUNK`] steps (centre, radius): what [`Sampled::nearest`]
    /// skips whole when it can't hold anything nearer.
    chunks: Vec<(Vec3, f32)>,
    pub length: f32,
    pub closed: bool,
}

/// Steps per chunk of a [`Sampled`].
const CHUNK: usize = 64;

/// How many splines [`Spline::sampled`] keeps per thread.
const KEPT: usize = 8;

impl Spline {
    /// How many stretches between points.
    pub fn segments(&self) -> usize {
        match (self.points.len(), self.closed) {
            (0 | 1, _) => 0,
            (n, true) => n,
            (n, false) => n - 1,
        }
    }

    fn point(&self, i: isize) -> SplinePoint {
        let n = self.points.len() as isize;
        let i = if self.closed {
            i.rem_euclid(n)
        } else {
            i.clamp(0, n - 1)
        };
        self.points[i as usize]
    }

    /// Where stretch `seg` is at `u` (0 to 1), with its tilt and width there.
    pub fn at(&self, seg: usize, u: f32) -> (Vec3, f32, f32) {
        let i = seg as isize;
        let (p1, p2) = (self.point(i), self.point(i + 1));
        let tilt = p1.tilt + (p2.tilt - p1.tilt) * u;
        let width = p1.width + (p2.width - p1.width) * u;
        if self.mode == SplineMode::Linear {
            return (p1.position.lerp(p2.position, u), tilt, width);
        }
        // The ends of an open spline: the curve continues straight beyond them.
        let p0 = if !self.closed && i == 0 {
            p1.position * 2.0 - p2.position
        } else {
            self.point(i - 1).position
        };
        let p3 = if !self.closed && i + 2 >= self.points.len() as isize {
            p2.position * 2.0 - p1.position
        } else {
            self.point(i + 2).position
        };
        let (u2, u3) = (u * u, u * u * u);
        let p = 0.5
            * ((2.0 * p1.position)
                + (p2.position - p0) * u
                + (2.0 * p0 - 5.0 * p1.position + 4.0 * p2.position - p3) * u2
                + (3.0 * p1.position - p0 - 3.0 * p2.position + p3) * u3);
        (p, tilt, width)
    }

    /// The spline followed closely (16 steps a stretch, more on long ones): what distances
    /// along it are measured on.
    pub fn sample(&self) -> Sampled {
        let mut points = Vec::new();
        let mut length = 0.0;
        let mut last: Option<Vec3> = None;
        for seg in 0..self.segments() {
            let a = self.point(seg as isize).position;
            let b = self.point(seg as isize + 1).position;
            let steps = ((a.distance(b) / 0.25).ceil() as usize).clamp(16, 4096);
            let first = if seg == 0 { 0 } else { 1 };
            for s in first..=steps {
                let (p, tilt, width) = self.at(seg, s as f32 / steps as f32);
                if let Some(l) = last {
                    length += l.distance(p);
                }
                last = Some(p);
                points.push((p, length, tilt, width));
            }
        }
        if points.is_empty()
            && let Some(p) = self.points.first()
        {
            points.push((p.position, 0.0, p.tilt, p.width));
        }
        let chunks = chunks(&points);
        Sampled {
            points,
            chunks,
            length,
            closed: self.closed,
        }
    }

    /// [`Spline::sample`], once: the last few splines sampled on this thread are kept, so
    /// asking a spline the same thing every frame (where each car is along the track) doesn't
    /// follow it all again each time. A spline that changed is sampled anew.
    pub fn sampled(&self) -> Rc<Sampled> {
        thread_local! {
            static KEPT_SPLINES: RefCell<Vec<(Spline, Rc<Sampled>)>> = const { RefCell::new(Vec::new()) };
        }
        KEPT_SPLINES.with_borrow_mut(|kept| {
            if let Some(i) = kept.iter().position(|(s, _)| s == self) {
                // The latest at the end, so the oldest goes first.
                let hit = kept.remove(i);
                let sampled = hit.1.clone();
                kept.push(hit);
                return sampled;
            }
            let sampled = Rc::new(self.sample());
            if kept.len() >= KEPT {
                kept.remove(0);
            }
            kept.push((self.clone(), sampled.clone()));
            sampled
        })
    }
}

/// The bounding sphere of each run of [`CHUNK`] steps of `points` (each run shares its last
/// point with the next one's first, so every step is in one).
fn chunks(points: &[(Vec3, f32, f32, f32)]) -> Vec<(Vec3, f32)> {
    let steps = points.len().saturating_sub(1);
    (0..steps.div_ceil(CHUNK))
        .map(|c| {
            let run = &points[c * CHUNK..=((c + 1) * CHUNK).min(steps)];
            let (lo, hi) = run.iter().fold(
                (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                |(lo, hi), p| (lo.min(p.0), hi.max(p.0)),
            );
            let centre = (lo + hi) * 0.5;
            let radius = run
                .iter()
                .map(|p| p.0.distance(centre))
                .fold(0.0f32, f32::max);
            (centre, radius)
        })
        .collect()
}

impl Sampled {
    /// The place `distance` meters along (wrapping round a closed spline, held at the ends of
    /// an open one).
    pub fn frame(&self, distance: f32) -> SplineFrame {
        let n = self.points.len();
        if n == 0 {
            return SplineFrame {
                position: Vec3::ZERO,
                forward: Vec3::Z,
                right: Vec3::X,
                up: Vec3::Y,
                width: 1.0,
                distance: 0.0,
            };
        }
        let d = if self.closed && self.length > 0.0 {
            distance.rem_euclid(self.length)
        } else {
            distance.max(0.0).min(self.length)
        };
        // The step it's in: the first sample at or past it.
        let i = self
            .points
            .partition_point(|p| p.1 < d)
            .clamp(1, n.saturating_sub(1).max(1));
        let (a, b) = (self.points[i - 1], self.points[i.min(n - 1)]);
        let span = (b.1 - a.1).max(1e-6);
        let t = ((d - a.1) / span).clamp(0.0, 1.0);
        let position = a.0.lerp(b.0, t);
        let forward = (b.0 - a.0).try_normalize().unwrap_or(Vec3::Z);
        let tilt = a.2 + (b.2 - a.2) * t;
        let width = a.3 + (b.3 - a.3) * t;
        // Upright (no twist along it), then leaning by the tilt.
        let flat_right = forward.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::X);
        let flat_up = flat_right.cross(forward).normalize_or(Vec3::Y);
        let lean = Quat::from_axis_angle(forward, -tilt.to_radians());
        SplineFrame {
            position,
            forward,
            right: lean * flat_right,
            up: lean * flat_up,
            width,
            distance: d,
        }
    }

    /// How far along the spline the point nearest `p` is, and that point.
    pub fn nearest(&self, p: Vec3) -> (f32, Vec3) {
        let mut best = (f32::MAX, 0.0, Vec3::ZERO);
        // The chunks nearest first; once a chunk's sphere is farther than the best found,
        // so is every chunk after it.
        let mut order: Vec<(f32, usize)> = self
            .chunks
            .iter()
            .enumerate()
            .map(|(i, (c, r))| ((c.distance(p) - r).max(0.0), i))
            .collect();
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        for (reach, c) in order {
            if reach * reach > best.0 {
                break;
            }
            let steps = self.points.len() - 1;
            for w in self.points[c * CHUNK..=((c + 1) * CHUNK).min(steps)].windows(2) {
                let (a, b) = (w[0], w[1]);
                let ab = b.0 - a.0;
                let t = if ab.length_squared() > 0.0 {
                    ((p - a.0).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let q = a.0 + ab * t;
                let d = q.distance_squared(p);
                if d < best.0 {
                    best = (d, a.1 + (b.1 - a.1) * t, q);
                }
            }
        }
        if best.0 == f32::MAX
            && let Some(only) = self.points.first()
        {
            return (0.0, only.0);
        }
        (best.1, best.2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The nearest point the slow way: every step.
    fn nearest_everywhere(s: &Sampled, p: Vec3) -> (f32, Vec3) {
        let mut best = (f32::MAX, 0.0, Vec3::ZERO);
        for w in s.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            let ab = b.0 - a.0;
            let t = ((p - a.0).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
            let q = a.0 + ab * t;
            if q.distance_squared(p) < best.0 {
                best = (q.distance_squared(p), a.1 + (b.1 - a.1) * t, q);
            }
        }
        (best.1, best.2)
    }

    #[test]
    fn the_nearest_point_skips_far_chunks_and_finds_the_same() {
        // A long winding loop: many chunks, some passing close to others.
        let points: Vec<Vec3> = (0..40)
            .map(|i| {
                let a = i as f32 / 40.0 * std::f32::consts::TAU;
                Vec3::new(
                    a.cos() * 300.0,
                    (a * 3.0).sin() * 5.0,
                    (a * 2.0).sin() * 150.0,
                )
            })
            .collect();
        let s = line(&points, true).sample();
        assert!(s.chunks.len() > 20, "{} chunks", s.chunks.len());
        for i in 0..200 {
            let a = i as f32 * 0.37;
            let p = Vec3::new(
                a.cos() * 280.0 + a * 3.0,
                a.sin() * 20.0,
                (a * 1.7).sin() * 170.0,
            );
            let (d, at) = s.nearest(p);
            let (d0, at0) = nearest_everywhere(&s, p);
            assert!(
                (at.distance(p) - at0.distance(p)).abs() < 1e-3,
                "{p}: {at} ({d}) vs {at0} ({d0})"
            );
        }
    }

    #[test]
    fn sampled_splines_are_kept_until_they_change() {
        let mut spline = line(
            &[Vec3::ZERO, Vec3::X * 10.0, Vec3::new(10.0, 0.0, 10.0)],
            false,
        );
        let a = spline.sampled();
        let b = spline.sampled();
        assert!(Rc::ptr_eq(&a, &b), "the same spline is sampled once");
        spline.points[2].position.z = 20.0;
        let c = spline.sampled();
        assert!(!Rc::ptr_eq(&a, &c), "a changed spline is sampled anew");
        assert!(c.length > a.length);
        assert_eq!(*c, spline.sample());
    }

    fn line(points: &[Vec3], closed: bool) -> Spline {
        Spline {
            points: points
                .iter()
                .map(|&position| SplinePoint {
                    position,
                    ..SplinePoint::default()
                })
                .collect(),
            closed,
            mode: SplineMode::Smooth,
        }
    }

    /// A smooth spline passes through its points; along a straight one, distances are
    /// meters, frames are upright and lean by the tilt.
    #[test]
    fn splines_pass_through_their_points_and_measure_meters() {
        let s = line(
            &[
                Vec3::ZERO,
                Vec3::new(0.0, 0.0, 10.0),
                Vec3::new(10.0, 0.0, 20.0),
            ],
            false,
        );
        for (i, p) in s.points.iter().enumerate().take(2) {
            assert!(s.at(i, 0.0).0.distance(p.position) < 1e-5);
        }
        assert!(s.at(1, 1.0).0.distance(s.points[2].position) < 1e-5);
        let straight = line(
            &[
                Vec3::ZERO,
                Vec3::new(0.0, 0.0, 10.0),
                Vec3::new(0.0, 0.0, 20.0),
            ],
            false,
        );
        let sampled = straight.sample();
        assert!((sampled.length - 20.0).abs() < 1e-3, "{}", sampled.length);
        let f = sampled.frame(5.0);
        assert!(f.position.distance(Vec3::new(0.0, 0.0, 5.0)) < 1e-3);
        assert!(f.forward.distance(Vec3::Z) < 1e-4);
        assert!(f.up.distance(Vec3::Y) < 1e-4);
        // Going +Z, the right is -X (seen from above, looking where it goes).
        assert!(f.right.distance(Vec3::NEG_X) < 1e-4, "{}", f.right);
        // Beyond the end: held there.
        assert!(
            sampled
                .frame(50.0)
                .position
                .distance(Vec3::new(0.0, 0.0, 20.0))
                < 1e-3
        );
        // Leaning 90°: up becomes the side.
        let mut banked = straight.clone();
        for p in &mut banked.points {
            p.tilt = 90.0;
        }
        let f = banked.sample().frame(5.0);
        assert!(f.up.y.abs() < 1e-4, "{}", f.up);
        let (along, at) = sampled.nearest(Vec3::new(3.0, 1.0, 12.0));
        assert!((along - 12.0).abs() < 1e-3 && at.distance(Vec3::new(0.0, 0.0, 12.0)) < 1e-3);
    }

    /// A closed spline goes round: back to its first point, distances wrapping.
    #[test]
    fn closed_splines_go_round() {
        let square = line(
            &[
                Vec3::ZERO,
                Vec3::new(10.0, 0.0, 0.0),
                Vec3::new(10.0, 0.0, 10.0),
                Vec3::new(0.0, 0.0, 10.0),
            ],
            true,
        );
        assert_eq!(square.segments(), 4);
        let s = square.sample();
        assert!(s.length > 35.0 && s.length < 45.0, "{}", s.length);
        let start = s.frame(0.0).position;
        assert!(s.frame(s.length).position.distance(start) < 1e-2);
        assert!(
            s.frame(s.length + 1.0)
                .position
                .distance(s.frame(1.0).position)
                < 1e-3
        );
        let mut linear = square;
        linear.mode = SplineMode::Linear;
        assert!((linear.sample().length - 40.0).abs() < 1e-3);
    }
}
