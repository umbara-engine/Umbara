//! What deforms a mesh beyond its skin and blend shapes, and what rides on it: a vertex
//! cache playing baked motion on it ([`VertexCache`]), and entities carried by a point of
//! another's surface as it moves ([`SurfaceAttachment`]).

use bevy_reflect::Reflect;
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
