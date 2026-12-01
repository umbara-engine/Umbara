//! Decals: a picture laid on whatever is inside a box (bullet holes, stains, road markings,
//! posters), following the shapes it lands on. The renderer projects them on the screen over
//! the opaque objects (those whose mesh renderer receives decals), lit there.

use bevy_reflect::Reflect;
use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::components::{Color, MaterialRef, TextureRef};

/// A decal: a box (its entity's place and turn, `size` meters) that lays its picture on the
/// surfaces inside it facing back along its forward (-Z). Its picture is its texture tinted
/// by its colour and opacity, or a material of its own.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Decal {
    pub enabled: bool,
    /// Width, height, and depth (how far along its forward it reaches).
    pub size: Vec3,
    pub texture: TextureRef,
    pub color: Color,
    pub opacity: f32,
    /// A material instead (its own surface and maps; a transparent or fade one, usually).
    pub material: MaterialRef,
}

impl Default for Decal {
    fn default() -> Self {
        Decal {
            enabled: true,
            size: Vec3::new(1.0, 1.0, 0.5),
            texture: TextureRef::default(),
            color: Color::WHITE,
            opacity: 1.0,
            material: MaterialRef::default(),
        }
    }
}
