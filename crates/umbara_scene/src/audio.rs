//! What scripts ask of the audio engine. Scripts don't play sounds themselves: they queue
//! [`AudioCommand`]s, which the host (the editor's Play mode, the player) hands to
//! `umbara_audio` after the frame.

use glam::Vec3;

use crate::components::EntityId;

#[derive(Clone, Debug, PartialEq)]
pub enum AudioCommand {
    /// Moves the entity's playing clip to `seconds` into it.
    Seek(EntityId, f32),
    /// A bus's filter: low-pass (muffled: underwater, behind a wall) or high-pass (thin: a
    /// radio, a phone) at `cutoff` hertz, with `resonance` (a peak at the cutoff, 0 to 1),
    /// reached over `seconds`. Off: everything through.
    BusFilter {
        bus: crate::components::AudioBus,
        filter: BusFilter,
        cutoff: f32,
        resonance: f32,
        seconds: f32,
    },
    /// A bus's reverb: how much of it is heard (`mix`, 0 to 1), how big the room sounds
    /// (`room`, 0 to 1: how long its echoes last) and how dull they are (`damping`, 0 to 1),
    /// reached over `seconds`.
    BusReverb {
        bus: crate::components::AudioBus,
        mix: f32,
        room: f32,
        damping: f32,
        seconds: f32,
    },
    /// Plays the entity's Audio Source from the start.
    Play(EntityId),
    Stop(EntityId),
    Pause(EntityId),
    /// Goes on after a pause.
    Resume(EntityId),
    /// Plays the entity's Audio Source from the start, rising from silence over `seconds`.
    FadeIn(EntityId, f32),
    /// Takes the entity's Audio Source to `to` of its volume over `seconds`; with `stop`, it
    /// stops once there (a fade out).
    Fade {
        id: EntityId,
        to: f32,
        seconds: f32,
        stop: bool,
    },
    /// A bus's volume (0 to 1), reached over `seconds`.
    Bus {
        bus: crate::components::AudioBus,
        volume: f32,
        seconds: f32,
    },
    /// Plays a clip once, over whatever else plays: from the entity's Audio Source (its
    /// volume, pitch and place), or at a point (`at`), or heard as it is.
    OneShot {
        clip: String,
        from: Option<EntityId>,
        at: Option<Vec3>,
        volume: f32,
        /// Times the source's pitch (1: as it is).
        pitch: f32,
        /// A synth's parameters to start with (a recorded clip has none).
        params: Vec<(String, f32)>,
    },
    /// Moves a parameter of the synth the entity's Audio Source plays (it glides there); kept
    /// for when it next plays, too.
    SetParam {
        id: EntityId,
        name: String,
        value: f32,
    },
    /// Fires an event of the synth the entity's Audio Source plays (a backfire, a hit).
    Trigger {
        id: EntityId,
        name: String,
    },
}

/// What a bus's filter lets through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusFilter {
    Off,
    /// What's below the cutoff: muffled.
    LowPass,
    /// What's above it: thin.
    HighPass,
}
