//! Navigation's components: agents that walk the scene's baked navmesh to where scripts send
//! them, and what shapes the bake (areas that cost more or can't be walked, links across
//! gaps, obstacles that move).

use bevy_reflect::Reflect;
use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Walks the scene's navmesh (Window > Navigation bakes it) to where scripts send it
/// (`self.agent.destination = target`): along the shortest way, slowing down to stop there,
/// steering round other agents, turning to face where it goes. With a Character Controller
/// on the entity, it moves through it (it collides and falls as characters do); else it's
/// put where it walks, on the ground (its origin `base_offset` above it).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct NavAgent {
    pub enabled: bool,
    /// Top speed (m/s).
    pub speed: f32,
    /// How fast it changes velocity (m/s²).
    pub acceleration: f32,
    /// How fast it turns to face where it goes (degrees a second).
    pub angular_speed: f32,
    /// It has arrived this near its destination.
    pub stopping_distance: f32,
    /// Its size, for steering round other agents (the navmesh keeps it off walls as it was
    /// baked for).
    pub radius: f32,
    pub height: f32,
    /// It steers round other agents.
    pub avoidance: bool,
    /// It turns to face where it goes.
    pub update_rotation: bool,
    /// How high its origin is above the ground it stands on.
    pub base_offset: f32,
}

impl Default for NavAgent {
    fn default() -> Self {
        NavAgent {
            enabled: true,
            speed: 3.5,
            acceleration: 8.0,
            angular_speed: 540.0,
            stopping_distance: 0.1,
            radius: 0.4,
            height: 1.8,
            avoidance: true,
            update_rotation: true,
            base_offset: 0.0,
        }
    }
}

/// Ground in its box (its size, centred on the entity, turned and scaled with it) costs more
/// to walk across (agents go round it when that's shorter for its cost), or can't be walked
/// at all. Read when the navmesh is baked.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct NavArea {
    pub enabled: bool,
    pub size: Vec3,
    /// Agents can walk it.
    pub walkable: bool,
    /// What a meter of it costs (1: as plain ground; 3: agents go up to three times as far
    /// to keep off it).
    pub cost: f32,
}

impl Default for NavArea {
    fn default() -> Self {
        NavArea {
            enabled: true,
            size: Vec3::new(4.0, 2.0, 4.0),
            walkable: true,
            cost: 3.0,
        }
    }
}

/// A way across what can't be walked (a gap to jump, a ledge to drop off, a ladder): from
/// the entity to `end` (in its space). Agents cross it in an arc, at their speed, and scripts
/// see them on it (`self.agent.on_link`).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct NavLink {
    pub enabled: bool,
    pub end: Vec3,
    /// Both ways (else only from the entity to `end`).
    pub bidirectional: bool,
    /// What a meter of it costs (1: as walking).
    pub cost: f32,
}

impl Default for NavLink {
    fn default() -> Self {
        NavLink {
            enabled: true,
            end: Vec3::new(0.0, 0.0, 3.0),
            bidirectional: true,
            cost: 1.0,
        }
    }
}

/// Something in agents' way that moves (a crate, a door, a car): its box (`size` round
/// `center`, turned and scaled with the entity). Carving, it cuts the navmesh under it once
/// it's still (agents' paths go round it); else agents only steer round it as they go.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct NavObstacle {
    pub enabled: bool,
    pub center: Vec3,
    pub size: Vec3,
    pub carve: bool,
}

impl Default for NavObstacle {
    fn default() -> Self {
        NavObstacle {
            enabled: true,
            center: Vec3::ZERO,
            size: Vec3::ONE,
            carve: true,
        }
    }
}
