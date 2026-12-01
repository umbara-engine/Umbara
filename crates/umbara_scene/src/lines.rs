//! Lines and trails: ribbons drawn through points, facing the camera. A Line Renderer
//! draws the points it's given (lasers, ropes, aiming arcs); a Trail Renderer leaves a
//! ribbon behind its entity as it moves, each point fading away after a while (sword
//! swings, tracers, skid marks).

use bevy_reflect::Reflect;
use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::Scene;
use crate::components::{Color, MaterialRef};
use crate::curves::{Curve, Gradient};

/// Which way a ribbon faces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum LineAlignment {
    /// Towards the camera looking at it.
    #[default]
    View,
    /// Along the entity's own forward (-Z): flat, like a mark on the ground.
    TransformZ,
}

/// How a texture lies along a ribbon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum LineTextureMode {
    /// Once along its whole length.
    #[default]
    Stretch,
    /// Once every `width` along it.
    Tile,
}

/// Draws a ribbon through points.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct LineRenderer {
    pub enabled: bool,
    pub points: Vec<Vec3>,
    /// The points are where they are in the world; otherwise in the entity's space (moving
    /// with it).
    pub world_space: bool,
    /// The last point joins the first.
    pub closed: bool,
    pub width: f32,
    /// Its width along its length (0 at the start, 1 at the end), times `width`.
    pub width_curve: Curve,
    /// Its colour and opacity along its length.
    pub color: Gradient,
    /// Its colour's brightness: above 1 it glows (with bloom).
    pub intensity: f32,
    /// Empty: unlit, see-through as its colour says. A material of its own is tinted by its
    /// colour too.
    pub material: MaterialRef,
    pub alignment: LineAlignment,
    pub texture_mode: LineTextureMode,
    pub cast_shadows: bool,
}

impl Default for LineRenderer {
    fn default() -> Self {
        LineRenderer {
            enabled: true,
            points: vec![Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0)],
            world_space: false,
            closed: false,
            width: 0.1,
            width_curve: Curve::linear(1.0, 1.0),
            color: Gradient::between(Color::WHITE, Color::WHITE),
            intensity: 1.0,
            material: MaterialRef::default(),
            alignment: LineAlignment::View,
            texture_mode: LineTextureMode::Stretch,
            cast_shadows: false,
        }
    }
}

/// Leaves a ribbon behind the entity as it moves.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct TrailRenderer {
    pub enabled: bool,
    /// Seconds a point lasts.
    pub time: f32,
    /// How far the entity must move for a new point.
    pub min_vertex_distance: f32,
    pub width: f32,
    /// Its width over a point's life (0 new, 1 about to go), times `width`.
    pub width_curve: Curve,
    /// Its colour and opacity over a point's life.
    pub color: Gradient,
    /// Its colour's brightness: above 1 it glows (with bloom).
    pub intensity: f32,
    /// Empty: unlit, see-through as its colour says. A material of its own is tinted by its
    /// colour too.
    pub material: MaterialRef,
    /// Adding points (off: what's there fades away; scripts turn it on and off).
    pub emitting: bool,
    pub texture_mode: LineTextureMode,
    pub cast_shadows: bool,
    /// Facing the camera, or flat along the entity's Z (skid marks, footprints: turn the
    /// entity so its Z points out of the ground).
    pub alignment: LineAlignment,
}

impl Default for TrailRenderer {
    fn default() -> Self {
        let mut color = Gradient::between(Color::WHITE, Color::WHITE);
        if let Some(k) = color.keys.last_mut() {
            k.opacity = 0.0;
        }
        TrailRenderer {
            enabled: true,
            time: 1.0,
            min_vertex_distance: 0.1,
            width: 0.2,
            width_curve: Curve::linear(1.0, 0.0),
            color,
            intensity: 1.0,
            material: MaterialRef::default(),
            emitting: true,
            texture_mode: LineTextureMode::Stretch,
            cast_shadows: false,
            alignment: LineAlignment::View,
        }
    }
}

/// A trail's points as it runs (not saved): where each was left and how old it is, oldest
/// first. The newest follows the entity.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrailPoints {
    pub points: Vec<(Vec3, f32)>,
}

/// Every trail one frame on: points age (and go when too old), the entity's moves leave
/// new ones.
pub fn step_trails(scene: &mut Scene, dt: f32) {
    let trails: Vec<(crate::Entity, TrailRenderer)> = scene
        .active_with::<TrailRenderer>()
        .into_iter()
        .filter_map(|e| scene.get::<TrailRenderer>(e).map(|t| (e, t)))
        .filter(|(_, t)| t.enabled)
        .collect();
    for (e, t) in trails {
        let at = scene.global_matrix(e).transform_point3(Vec3::ZERO);
        let mut tp = scene.get::<TrailPoints>(e).unwrap_or_default();
        for p in &mut tp.points {
            p.1 += dt;
        }
        let life = t.time.max(1e-3);
        tp.points.retain(|p| p.1 < life);
        if t.emitting {
            // The last point (the head) follows the entity; once it's far enough from the
            // point before it, it stays there and a new head starts.
            let n = tp.points.len();
            if n < 2 {
                tp.points.push((at, 0.0));
            } else {
                tp.points[n - 1] = (at, 0.0);
                if tp.points[n - 2].0.distance(at) >= t.min_vertex_distance.max(1e-4) {
                    tp.points.push((at, 0.0));
                }
            }
        }
        scene.insert(e, tp);
    }
}

/// Takes a trail's points away (scripts' `trail:clear()`).
pub fn clear_trail(scene: &mut Scene, e: crate::Entity) {
    if scene.has::<TrailPoints>(e) {
        scene.insert(e, TrailPoints::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::Transform;

    #[test]
    fn trails_follow_their_entity_and_fade() {
        let mut scene = Scene::new("t");
        let e = scene.spawn("Comet", None);
        scene.insert(
            e,
            TrailRenderer {
                time: 0.5,
                min_vertex_distance: 0.5,
                ..Default::default()
            },
        );
        for i in 0..10 {
            scene.set_transform(
                e,
                Transform::from_position(Vec3::new(i as f32 * 0.25, 0.0, 0.0)),
            );
            step_trails(&mut scene, 0.1);
        }
        let Some(tp) = scene.get::<TrailPoints>(e) else {
            unreachable!("points were left");
        };
        // Points every half a meter, the head where it is, none older than half a second.
        let head = tp.points.last().map(|p| p.0);
        assert_eq!(head, Some(Vec3::new(2.25, 0.0, 0.0)));
        assert!(tp.points.iter().all(|p| p.1 < 0.5));
        assert!(
            tp.points.len() >= 2 && tp.points.len() <= 4,
            "{:?}",
            tp.points
        );
        let mut t = scene.get::<TrailRenderer>(e).unwrap_or_default();
        t.emitting = false;
        scene.insert(e, t);
        for _ in 0..6 {
            step_trails(&mut scene, 0.1);
        }
        assert!(
            scene
                .get::<TrailPoints>(e)
                .is_some_and(|tp| tp.points.is_empty())
        );
    }
}
