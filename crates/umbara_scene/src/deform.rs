//! What deforms a mesh beyond its skin and blend shapes, and what rides on it: a vertex
//! cache playing baked motion on it ([`VertexCache`]), cloth simulated as the game runs
//! ([`Cloth`]), and entities carried by a point of another's surface as it moves
//! ([`SurfaceAttachment`]).

use std::sync::Arc;

use bevy_reflect::Reflect;
use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::components::{EntityId, VertexCacheRef};

/// Plays a vertex cache (`.pc2`: where every vertex is, sample by sample, as a modelling tool
/// or a simulation baked it) on the entity's Mesh Renderer: a face's performance, a cloth's
/// fall. The mesh's vertices find their points by where they are in the cache's first sample
/// (vertices split at seams share theirs); its normals are made again.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct VertexCache {
    pub enabled: bool,
    pub cache: VertexCacheRef,
    /// Its frames a second (as the tool that made it ran).
    pub frame_rate: f32,
    /// Where it is, in seconds from its start. Playing, it goes on from there; animations and
    /// scripts move it.
    pub time: f32,
    /// Plays by itself, with the game's time.
    pub play: bool,
    pub speed: f32,
    /// Starts over at its end (or holds its last sample).
    pub looping: bool,
}

impl Default for VertexCache {
    fn default() -> Self {
        VertexCache {
            enabled: true,
            cache: VertexCacheRef::default(),
            frame_rate: 30.0,
            time: 0.0,
            play: true,
            speed: 1.0,
            looping: true,
        }
    }
}

/// Carries the entity (and its children) on another's surface as it deforms: skinned,
/// mixed by blend shapes or played by a vertex cache. It holds to the point of `target`'s
/// mesh nearest where it was when it first met it, turning as the surface there turns: eyes,
/// brows and teeth on a face, buttons on cloth, hair cards on a scalp. Drawn there (and its
/// children); physics and scripts see it where its Transform puts it.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct SurfaceAttachment {
    pub enabled: bool,
    /// The entity whose Mesh Renderer's surface carries it.
    pub target: EntityId,
}

impl Default for SurfaceAttachment {
    fn default() -> Self {
        SurfaceAttachment {
            enabled: true,
            target: EntityId(0),
        }
    }
}

/// What holds a cloth where its mesh puts it (carried by its entity as it moves).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Reflect, Serialize, Deserialize)]
pub enum ClothPins {
    /// Its highest vertices as it starts (within `pin_band` of its height of its top): a
    /// curtain's, a flag's, a banner's.
    #[default]
    Top,
    /// The vertices whose colour's red is under a half, as painted in a modelling tool.
    VertexColor,
    /// Strands' roots: the vertices at the start of their texture's V (0), as hair's ribbons
    /// have them.
    Roots,
    /// Nothing: it falls whole.
    None,
}

/// Simulates the entity's Mesh Renderer's mesh as cloth while the game runs: its vertices
/// fall and swing, held together by its edges and folds, blown by the wind and kept out of
/// colliders (vertices split at seams move as one). Strands of hair too (their ribbons' points
/// chained, held by their roots). Some are held where the mesh puts them
/// (`pins`), carried as the entity moves. Its cost grows with the mesh's vertices and
/// `substeps`: a few hundred to a couple of thousand vertices suit it.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Cloth {
    pub enabled: bool,
    pub pins: ClothPins,
    /// For pins at its top: how close to it, as a part of its height (0 to 1).
    pub pin_band: f32,
    /// How much its edges hold their length (0 to 1): 1, as cloth does; less, rubbery.
    pub stretch: f32,
    /// How much its folds hold their angle (0 to 1): silk low, canvas high.
    pub bend: f32,
    /// How quickly it settles: the share of its speed lost a second, about.
    pub damping: f32,
    pub gravity_scale: f32,
    /// The wind on it (world, meters a second), and how much it gusts and veers (0 to 1).
    pub wind: Vec3,
    pub turbulence: f32,
    /// How much the air pushes it (and holds it back as it moves).
    pub drag: f32,
    /// Kept out of the colliders on `collision_layers` (not its own entity's).
    pub collide: bool,
    pub collision_layers: u32,
    /// How far it keeps from what it touches (meters), and how much it holds where it touches
    /// (0 to 1).
    pub thickness: f32,
    pub friction: f32,
    /// Small steps a physics step: more hold it stiffer and steadier, and cost more.
    pub substeps: u32,
}

impl Default for Cloth {
    fn default() -> Self {
        Cloth {
            enabled: true,
            pins: ClothPins::Top,
            pin_band: 0.02,
            stretch: 1.0,
            bend: 0.2,
            damping: 1.0,
            gravity_scale: 1.0,
            wind: Vec3::ZERO,
            turbulence: 0.5,
            drag: 0.3,
            collide: true,
            collision_layers: u32::MAX,
            thickness: 0.02,
            friction: 0.3,
            substeps: 10,
        }
    }
}

/// Where a cloth's vertices are as physics last moved it, and its normals (its entity's
/// space, one per vertex of its mesh): drawn in place of the mesh's. Not saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClothPose {
    pub positions: Arc<Vec<[f32; 3]>>,
    pub normals: Arc<Vec<[f32; 3]>>,
    /// Goes up each time it moves.
    pub revision: u64,
}
