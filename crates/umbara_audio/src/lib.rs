//! Umbara's audio: a scene's Audio Sources played with [kira](https://docs.rs/kira), heard
//! from its Audio Listener.
//!
//! The host runs [`Audio::update`] once a frame, after scripts: it plays what starts (sources
//! that play on start, and what scripts asked for with [`AudioCommand`]s), follows sources and
//! the listener as they move, applies their volume, pitch and looping, and stops what is gone.
//! [`Audio::playing_in`] tells scripts what still plays. Without a sound device everything is
//! silent and [`Audio::error`] says why.
//!
//! Spatial sources are heard from the first enabled Audio Listener: panned, or rendered
//! binaurally for headphones (its HRTF, see [`spatial`]), with the reverb of the Reverb
//! Zones it's in ([`reverb_at`]). After the update, [`Audio::occlude`] muffles those behind
//! colliders, by rays the host casts through its physics world.
//!
//! A clip is a recording (WAV, Ogg, MP3, FLAC…) or a [`synth`] (`.usynth`): a sound made as
//! it plays, whose parameters scripts move ([`AudioCommand::SetParam`]) and whose events they
//! fire ([`AudioCommand::Trigger`]). A synth whose file changes while it plays starts again
//! from the new one.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;

use glam::{Quat, Vec3};
use kira::backend::Backend;
use kira::effect::filter::{FilterBuilder, FilterHandle, FilterMode};
use kira::effect::reverb::{ReverbBuilder, ReverbHandle};
use kira::listener::ListenerHandle;
#[cfg(not(target_arch = "wasm32"))]
use kira::sound::FromFileError;
use kira::sound::PlaybackState;
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle};
#[cfg(not(target_arch = "wasm32"))]
use kira::sound::streaming::{StreamingSoundData, StreamingSoundHandle};
use kira::track::{
    SendTrackBuilder, SendTrackHandle, SpatialTrackBuilder, SpatialTrackHandle, TrackBuilder,
    TrackHandle,
};
use kira::{AudioManager, AudioManagerSettings, Decibels, Easing, Mix, Tween};
use umbara_scene::audio::{AudioCommand, BusFilter};
use umbara_scene::components::{
    AudioBus, AudioListener, AudioSource, EntityId, ReverbZone, Spatialization,
};
use umbara_scene::{Entity, Scene};
use web_time::Instant;

use spatial::{SpatialControl, SpatialEffectBuilder};
use synth::{Program, SynthData, SynthHandle};

pub mod spatial;
pub mod synth;

pub use kira::backend::DefaultBackend;
pub use kira::backend::mock::MockBackend;

/// Where clips come from: a clip's file bytes by GUID.
pub type ClipSource<'a> = dyn FnMut(&str) -> Option<Arc<Vec<u8>>> + 'a;

/// A linear volume (0 to 1) in decibels, as kira takes it.
fn decibels(v: f32) -> Decibels {
    if v <= 0.001 {
        Decibels::SILENCE
    } else {
        Decibels((20.0 * v.log10()).max(Decibels::SILENCE.0))
    }
}

fn mint(v: Vec3) -> mint::Vector3<f32> {
    mint::Vector3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

fn mint_q(q: Quat) -> mint::Quaternion<f32> {
    mint::Quaternion {
        v: mint(Vec3::new(q.x, q.y, q.z)),
        s: q.w,
    }
}

/// Where `at` is from a listener at `pose` (where it is, which way it turns), in the
/// listener's own space: +X its right, +Y its up, -Z ahead.
fn towards((from, turn): (Vec3, Quat), at: Vec3) -> Vec3 {
    turn.inverse() * (at - from)
}

/// The points an occlusion ray from `from` goes to: `at`, and three round it `spread` away
/// (across the way to it).
fn around(from: Vec3, at: Vec3, spread: f32) -> [Vec3; OCCLUSION_RAYS] {
    let way = (at - from).normalize_or_zero();
    if way == Vec3::ZERO {
        return [at; OCCLUSION_RAYS];
    }
    let u = way.any_orthonormal_vector() * spread;
    let v = way.cross(u);
    let (c, s) = (-0.5, 0.75f32.sqrt());
    [at, at + u, at + u * c + v * s, at + u * c - v * s]
}

/// The body an entity is on (its own or an ancestor's Rigid Body or Character Controller).
fn body_of(scene: &Scene, e: Entity) -> Option<Entity> {
    use umbara_scene::components::{CharacterController, RigidBody};
    scene
        .ancestors_and_self(e)
        .find(|&a| scene.has::<RigidBody>(a) || scene.has::<CharacterController>(a))
}

const NOW: Tween = Tween {
    start_time: kira::StartTime::Immediate,
    duration: std::time::Duration::ZERO,
    easing: Easing::Linear,
};

/// What's heard changing "at once" (stopping, pausing, a new volume): over a few
/// milliseconds, as a jump in the wave clicks.
const QUICK: Tween = Tween {
    start_time: kira::StartTime::Immediate,
    duration: std::time::Duration::from_millis(10),
    easing: Easing::Linear,
};

/// The longest a script's change may take (a day): longer can't be a duration.
const LONGEST: f32 = 86_400.0;

/// A change over `seconds` (none for what isn't a number).
fn over(seconds: f32) -> Tween {
    Tween {
        start_time: kira::StartTime::Immediate,
        duration: std::time::Duration::from_secs_f32(finite(seconds, 0.0).clamp(0.0, LONGEST)),
        easing: Easing::Linear,
    }
}

/// `v`, or `or` where it isn't a number (NaN or infinite): kira takes no such values.
fn finite(v: f32, or: f32) -> f32 {
    if v.is_finite() { v } else { or }
}

/// A clip's bytes, shared, as a stream reads them.
#[cfg(not(target_arch = "wasm32"))]
struct Bytes(Arc<Vec<u8>>);

#[cfg(not(target_arch = "wasm32"))]
impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

/// A sound playing: decoded beforehand, or as it plays (not in the browser, which has no
/// threads to decode in: there every sound is decoded beforehand).
enum Playing {
    Static(StaticSoundHandle),
    #[cfg(not(target_arch = "wasm32"))]
    Stream(StreamingSoundHandle<FromFileError>),
    Synth(SynthHandle),
}

impl Playing {
    fn state(&self) -> PlaybackState {
        match self {
            Playing::Static(h) => h.state(),
            #[cfg(not(target_arch = "wasm32"))]
            Playing::Stream(h) => h.state(),
            Playing::Synth(h) if h.finished() => PlaybackState::Stopped,
            Playing::Synth(h) if h.stopping() => PlaybackState::Stopping,
            Playing::Synth(h) if h.is_paused() => PlaybackState::Paused,
            Playing::Synth(_) => PlaybackState::Playing,
        }
    }

    fn stop(&mut self) {
        self.stop_over(QUICK);
    }

    fn stop_over(&mut self, tween: Tween) {
        match self {
            Playing::Static(h) => h.stop(tween),
            #[cfg(not(target_arch = "wasm32"))]
            Playing::Stream(h) => h.stop(tween),
            Playing::Synth(h) => h.stop(tween.duration.as_secs_f32()),
        }
    }

    fn volume_over(&mut self, v: f32, tween: Tween) {
        match self {
            Playing::Static(h) => h.set_volume(decibels(v), tween),
            #[cfg(not(target_arch = "wasm32"))]
            Playing::Stream(h) => h.set_volume(decibels(v), tween),
            Playing::Synth(h) => h.set_volume(v, tween.duration.as_secs_f32()),
        }
    }

    fn position(&self) -> f64 {
        match self {
            Playing::Static(h) => h.position(),
            #[cfg(not(target_arch = "wasm32"))]
            Playing::Stream(h) => h.position(),
            Playing::Synth(h) => h.time(),
        }
    }

    fn seek_to(&mut self, seconds: f64) {
        match self {
            Playing::Static(h) => h.seek_to(seconds),
            #[cfg(not(target_arch = "wasm32"))]
            Playing::Stream(h) => h.seek_to(seconds),
            // A synth is made as it plays: there's nowhere to jump to.
            Playing::Synth(_) => {}
        }
    }

    fn pause(&mut self, pause: bool) {
        match (self, pause) {
            (Playing::Static(h), true) => h.pause(QUICK),
            (Playing::Static(h), false) => h.resume(QUICK),
            #[cfg(not(target_arch = "wasm32"))]
            (Playing::Stream(h), true) => h.pause(QUICK),
            #[cfg(not(target_arch = "wasm32"))]
            (Playing::Stream(h), false) => h.resume(QUICK),
            (Playing::Synth(h), pause) => h.pause(pause),
        }
    }

    /// The synth it plays, if it's one.
    fn synth(&self) -> Option<&SynthHandle> {
        match self {
            Playing::Synth(h) => Some(h),
            _ => None,
        }
    }

    /// Applies what `a` says: its volume (by the fade's share) over `volume`, only when the
    /// volume changed, so that a fade going on isn't cut short by another change.
    fn apply(&mut self, a: &Applied, fade: f32, volume: Option<Tween>, looping_changed: bool) {
        if let Some(tween) = volume {
            self.volume_over(a.volume * fade, tween);
        }
        match self {
            Playing::Static(h) => {
                h.set_playback_rate(f64::from(a.pitch), NOW);
                if looping_changed {
                    if a.looping {
                        h.set_loop_region(..);
                    } else {
                        h.set_loop_region(None);
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Playing::Stream(h) => {
                h.set_playback_rate(f64::from(a.pitch), NOW);
                if looping_changed {
                    if a.looping {
                        h.set_loop_region(..);
                    } else {
                        h.set_loop_region(None);
                    }
                }
            }
            Playing::Synth(h) => {
                h.set_pitch(a.pitch);
                h.set_looping(a.looping);
            }
        }
    }
}

/// A clip, ready to play: a recording, decoded, or a synth, read and checked.
#[derive(Clone)]
enum Clip {
    Recorded(Box<StaticSoundData>),
    /// With the file's bytes it was read from: other bytes, a changed file.
    Synth(Arc<Program>, Arc<Vec<u8>>),
}

impl Clip {
    /// Its length in seconds (0: a synth that plays until it's stopped).
    fn length(&self) -> f64 {
        match self {
            Clip::Recorded(d) => d.duration().as_secs_f64(),
            Clip::Synth(p, _) => p.length().map_or(0.0, f64::from),
        }
    }
}

/// A synth to play as `a` says, with its parameters set first.
fn synth_data(program: Arc<Program>, a: &Applied, params: &[(String, f32)]) -> SynthData {
    params.iter().fold(
        SynthData::new(program)
            .volume(a.volume)
            .pitch(a.pitch)
            .looping(a.looping),
        |d, (name, v)| d.with(name, *v),
    )
}

/// A recording's samples, one channel, for a synth to play.
fn mono(d: &StaticSoundData) -> synth::Samples {
    (
        d.frames.iter().map(|f| (f.left + f.right) * 0.5).collect(),
        d.sample_rate,
    )
}

/// What a source was set to last, to change only what changed.
#[derive(Clone, PartialEq)]
struct Applied {
    volume: f32,
    pitch: f32,
    looping: bool,
    spatial: bool,
    distances: (f32, f32),
    streaming: bool,
    bus: AudioBus,
    /// Muffled behind colliders: how much at most (0 to 1), when it is.
    occlusion: Option<f32>,
    /// How much of it goes to the reverb zones' reverb (0 to 1).
    reverb_send: f32,
}

impl Applied {
    fn of(s: &AudioSource) -> Applied {
        Applied {
            volume: if s.mute {
                0.0
            } else {
                finite(s.volume, 0.0).clamp(0.0, 1.0)
            },
            pitch: finite(s.pitch, 1.0).clamp(0.05, 8.0),
            looping: s.looping,
            spatial: s.spatial,
            distances: distances(s),
            streaming: s.streaming,
            bus: s.bus,
            occlusion: (s.spatial && s.occlusion)
                .then(|| finite(s.occlusion_strength, 1.0).clamp(0.0, 1.0)),
            reverb_send: finite(s.reverb_send, 0.0).clamp(0.0, 1.0),
        }
    }
}

fn distances(s: &AudioSource) -> (f32, f32) {
    let min = finite(s.min_distance, 1.0).max(0.01);
    (min, finite(s.max_distance, 50.0).max(min + 0.01))
}

/// What kira's panning does to spatial sounds (0 to 1; none while they're binaural).
const PANNING: f32 = 0.75;

/// A spatial sound's own track, placed where it plays, and its effect's controls.
struct Placed {
    track: SpatialTrackHandle,
    control: Arc<SpatialControl>,
}

/// An Audio Source the engine follows.
struct Source {
    clip: String,
    /// Spatial sources play on a track of their own, placed where the entity is.
    track: Option<Placed>,
    sound: Option<Playing>,
    applied: Applied,
    /// A fade's share of its volume (1 without one).
    fade: f32,
    /// When the fade going on ends: a new volume meanwhile gets there by then too.
    fade_ends: Option<Instant>,
    /// How long its clip is, in seconds (0 until it plays).
    length: f64,
    /// Its synth's parameters as scripts last set them: what it starts with when it plays.
    params: Vec<(String, f32)>,
    /// The synth file it plays, as it was read (to start again when it changes).
    synth: Option<Arc<Vec<u8>>>,
    /// Its synth's file broke while it played: it plays again once it's mended.
    waiting: bool,
    /// How hidden it is from the listener (0 to 1): the share of its rays last blocked…
    hidden: f32,
    /// …and how muffled it is, gliding there.
    muffled: f32,
}

/// A part of the mix (music, effects…), with its effects: off until scripts turn them on.
struct Bus {
    track: TrackHandle,
    low_pass: FilterHandle,
    high_pass: FilterHandle,
    reverb: ReverbHandle,
}

/// How many spatial sources (and placed one-shots) each bus has room for.
const SPATIAL_TRACKS: usize = 1024;

/// The reverb of the reverb zones: a send track every spatial sound goes to, with a reverb.
struct Reverb {
    send: SendTrackHandle,
    effect: ReverbHandle,
    /// What it was last set to.
    mix: ReverbMix,
}

/// A reverb heard where the listener is: [`reverb_at`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReverbMix {
    /// How big the place sounds (0 to 1: how long its echoes last).
    pub room: f32,
    /// How dull the echoes are, 0 to 1.
    pub damping: f32,
    /// How much of it is heard, 0 to 1 (none: no reverb).
    pub wet: f32,
}

impl ReverbMix {
    /// `t` of the way to `to`.
    fn lerp(self, to: ReverbMix, t: f32) -> ReverbMix {
        ReverbMix {
            room: self.room + (to.room - self.room) * t,
            damping: self.damping + (to.damping - self.damping) * t,
            wet: self.wet + (to.wet - self.wet) * t,
        }
    }

    fn close_to(&self, o: &ReverbMix) -> bool {
        (self.room - o.room).abs() < 1e-3
            && (self.damping - o.damping).abs() < 1e-3
            && (self.wet - o.wet).abs() < 1e-3
    }
}

/// How long the reverb takes to follow the listener from one zone's to another's.
const REVERB_GLIDE: Tween = Tween {
    start_time: kira::StartTime::Immediate,
    duration: std::time::Duration::from_millis(250),
    easing: Easing::Linear,
};

/// The reverb heard at `at` (the listener's place): the enabled Reverb Zones it's in or near,
/// blended in priority order (the lowest first), each over those before it by how much it
/// counts there ([`ReverbZone::weight`]). The first sets the room; its wet level fades in.
/// Nowhere near one: no reverb.
pub fn reverb_at(scene: &Scene, at: Vec3) -> ReverbMix {
    let mut zones: Vec<(f32, ReverbZone, glam::Mat4)> = scene
        .active_with::<ReverbZone>()
        .into_iter()
        .filter_map(|e| {
            let z = scene.get::<ReverbZone>(e).filter(|z| z.enabled)?;
            Some((z.priority, z, scene.global_matrix(e)))
        })
        .collect();
    zones.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut mix: Option<ReverbMix> = None;
    for (_, z, world) in zones {
        let w = z.weight(world, at);
        if w <= 0.0 {
            continue;
        }
        let (room, damping) = z.room_and_damping();
        let to = ReverbMix {
            room: finite(room, 0.5).clamp(0.0, 1.0),
            damping: finite(damping, 0.5).clamp(0.0, 1.0),
            wet: finite(z.wet, 0.0).clamp(0.0, 1.0),
        };
        mix = Some(match mix {
            None => ReverbMix {
                wet: to.wet * w,
                ..to
            },
            Some(m) => m.lerp(to, w),
        });
    }
    mix.unwrap_or_default()
}

/// A sound playing once, over the rest, with its own track when placed (and where).
type OneShot = (Option<(Placed, Vec3)>, Playing);

/// Asks the physics world whether a solid collider on the layers in a mask stands between two
/// points, leaving out those of the entities the last argument says (those of what's at either
/// end of the ray): see [`Audio::occlude`].
pub type Blocked<'a> = dyn FnMut(Vec3, Vec3, u32, &dyn Fn(Entity) -> bool) -> bool + 'a;

/// Rays cast from the listener to each occluded source: to it, and to three points round it
/// (this far from it, in meters), the share blocked being how hidden it is.
const OCCLUSION_RAYS: usize = 4;
const OCCLUSION_SPREAD: f32 = 0.4;
/// The most rays cast a frame: sources take turns past it (16 sources a frame).
const OCCLUSION_BUDGET: usize = 64;
/// How long a source takes to get most of the way to muffled or clear, in seconds.
const OCCLUSION_SECONDS: f32 = 0.15;

/// A scene's sound.
pub struct Audio<B: Backend = DefaultBackend> {
    manager: Option<AudioManager<B>>,
    /// Every sound of the game goes through it: pausing it pauses them all.
    group: Option<TrackHandle>,
    /// The mix's parts, under the group: each source plays on its bus.
    buses: HashMap<AudioBus, Bus>,
    /// Time stands still: the buses that follow time are paused.
    frozen: bool,
    listener: Option<ListenerHandle>,
    /// Where the listener is and which way it faces, as last found.
    pose: (Vec3, Quat),
    /// Spatial sounds are rendered binaurally (the listener's HRTF) rather than panned.
    hrtf: bool,
    /// The listener's entity, and the layers whose colliders muffle sounds.
    listener_entity: Option<Entity>,
    occlusion_mask: u32,
    /// Where the next frame's occlusion rays start among the sources that want them.
    occlusion_turn: usize,
    /// The reverb spatial sounds send to, as the reverb zones round the listener make it.
    reverb: Option<Reverb>,
    /// The game's volume (the reverb's return goes by it too).
    volume: f32,
    sources: HashMap<Entity, Source>,
    /// The sources of entities that live on into the next scene (`Scene.dont_destroy`), by
    /// their ids: the next update finds them there and they go on.
    moving: Vec<(EntityId, Source)>,
    one_shots: Vec<OneShot>,
    /// Decoded clips and read synths by GUID (`None`: it couldn't be read).
    clips: HashMap<String, Option<Clip>>,
    /// The clips asked for since the last scene began: on another, the others are let go
    /// (those of the scene before last), so the cache holds about two scenes' worth.
    clips_used: HashSet<String>,
    error: Option<String>,
    /// Problems to show once each (a clip that can't be read…).
    warnings: Vec<String>,
    /// Those told already.
    told: HashSet<String>,
    paused: bool,
}

impl Audio<DefaultBackend> {
    /// Audio on the system's sound device (silent without one).
    pub fn new() -> Self {
        Self::with_settings(AudioManagerSettings::default())
    }
}

impl Default for Audio<DefaultBackend> {
    fn default() -> Self {
        Self::new()
    }
}

impl<B: Backend> Audio<B>
where
    B::Error: std::fmt::Debug,
{
    pub fn with_settings(mut settings: AudioManagerSettings<B>) -> Self {
        // A track per spatial source: room for busy scenes.
        settings.capacities.sub_track_capacity = 1024;
        let mut audio = Audio {
            manager: None,
            group: None,
            buses: HashMap::new(),
            frozen: false,
            listener: None,
            pose: (Vec3::ZERO, Quat::IDENTITY),
            hrtf: false,
            listener_entity: None,
            occlusion_mask: u32::MAX,
            occlusion_turn: 0,
            reverb: None,
            volume: 1.0,
            sources: HashMap::new(),
            moving: Vec::new(),
            one_shots: Vec::new(),
            clips: HashMap::new(),
            clips_used: HashSet::new(),
            error: None,
            warnings: Vec::new(),
            told: HashSet::new(),
            paused: false,
        };
        match AudioManager::<B>::new(settings) {
            Ok(mut m) => {
                audio.group = m
                    .add_sub_track(
                        TrackBuilder::new()
                            .sound_capacity(1024)
                            .sub_track_capacity(SPATIAL_TRACKS),
                    )
                    .ok();
                if let Some(g) = audio.group.as_mut() {
                    for bus in AudioBus::ALL {
                        // Its effects, all the way dry (as if they weren't there) at first.
                        // Room for a track per spatial source on it (kira's 128 by default:
                        // those past it would play unplaced).
                        let mut b = TrackBuilder::new()
                            .sound_capacity(1024)
                            .sub_track_capacity(SPATIAL_TRACKS);
                        let low_pass = b.add_effect(
                            FilterBuilder::new()
                                .mode(FilterMode::LowPass)
                                .cutoff(20_000.0)
                                .mix(Mix::DRY),
                        );
                        let high_pass = b.add_effect(
                            FilterBuilder::new()
                                .mode(FilterMode::HighPass)
                                .cutoff(10.0)
                                .mix(Mix::DRY),
                        );
                        let reverb = b.add_effect(ReverbBuilder::new().mix(Mix::DRY));
                        if let Ok(track) = g.add_sub_track(b) {
                            audio.buses.insert(
                                bus,
                                Bus {
                                    track,
                                    low_pass,
                                    high_pass,
                                    reverb,
                                },
                            );
                        }
                    }
                }
                audio.listener = m
                    .add_listener(mint(Vec3::ZERO), mint_q(Quat::IDENTITY))
                    .ok();
                // The reverb zones' reverb: all of it wet, silent until the listener nears
                // a zone.
                let mut b = SendTrackBuilder::new().volume(Decibels::SILENCE);
                let effect = b.add_effect(ReverbBuilder::new().mix(Mix::WET));
                audio.reverb = m.add_send_track(b).ok().map(|send| Reverb {
                    send,
                    effect,
                    mix: ReverbMix::default(),
                });
                audio.manager = Some(m);
            }
            Err(e) => audio.error = Some(format!("No sound: {e:?}")),
        }
        audio
    }

    /// Why there is no sound, if there isn't.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Problems since this was last asked (clips that couldn't be read), once each.
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    /// The backend, for tests driving the mock one.
    pub fn backend_mut(&mut self) -> Option<&mut B> {
        self.manager.as_mut().map(AudioManager::backend_mut)
    }

    /// A problem, told once.
    fn warn(&mut self, w: String) {
        if self.told.insert(w.clone()) {
            self.warnings.push(w);
        }
    }

    /// The clip `guid`, decoded or read (once).
    fn clip(&mut self, guid: &str, source: &mut ClipSource) -> Option<Clip> {
        if guid.is_empty() {
            return None;
        }
        if !self.clips_used.contains(guid) {
            self.clips_used.insert(guid.to_owned());
        }
        if let Some(c) = self.clips.get(guid) {
            return c.clone();
        }
        // Nothing yet while it's read: a synth that plays itself finds nothing.
        self.clips.insert(guid.to_owned(), None);
        let clip = source(guid).and_then(|bytes| self.read_clip(guid, bytes, source));
        self.clips.insert(guid.to_owned(), clip.clone());
        clip
    }

    fn read_clip(
        &mut self,
        guid: &str,
        bytes: Arc<Vec<u8>>,
        source: &mut ClipSource,
    ) -> Option<Clip> {
        if synth::is_synth(&bytes) {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let mut samples = |g: &str| match self.clip(g, source) {
                Some(Clip::Recorded(d)) => Some(mono(&d)),
                _ => None,
            };
            return match Program::parse(&text, &mut samples) {
                Ok(p) => Some(Clip::Synth(Arc::new(p), bytes)),
                Err(e) => {
                    self.warn(format!("A synth ({guid}) can't be read: {e}"));
                    None
                }
            };
        }
        match StaticSoundData::from_cursor(Cursor::new(bytes.as_ref().clone())) {
            Ok(d) => Some(Clip::Recorded(Box::new(d))),
            Err(e) => {
                self.warn(format!("An audio clip ({guid}) can't be read: {e}"));
                None
            }
        }
    }

    /// A clip's sound as `s` plays it.
    fn sound(data: StaticSoundData, s: &Applied) -> StaticSoundData {
        let data = data
            .volume(decibels(s.volume))
            .playback_rate(f64::from(s.pitch));
        if s.looping {
            data.loop_region(..)
        } else {
            data
        }
    }

    /// One frame: plays, follows and stops the scene's sources (see the crate's docs).
    pub fn update(&mut self, scene: &Scene, commands: Vec<AudioCommand>, clips: &mut ClipSource) {
        if self.manager.is_none() {
            return;
        }
        // What lived on from the last scene: its sources go on, on its entities in this one.
        for (id, mut s) in std::mem::take(&mut self.moving) {
            match scene.entity(id) {
                Some(e) => {
                    self.sources.insert(e, s);
                }
                None => {
                    if let Some(h) = s.sound.as_mut() {
                        h.stop();
                    }
                }
            }
        }
        // The listener: the first enabled one.
        let listener = scene
            .active_with::<AudioListener>()
            .into_iter()
            .find_map(|e| {
                scene
                    .get::<AudioListener>(e)
                    .filter(|l| l.enabled)
                    .map(|l| (e, l))
            });
        if let (Some((e, _)), Some(l)) = (listener, self.listener.as_mut()) {
            let (_, r, p) = scene.global_matrix(e).to_scale_rotation_translation();
            // (Not where it isn't a number: scaled to nothing, it has no turn.)
            if p.is_finite() {
                l.set_position(mint(p), NOW);
                self.pose.0 = p;
            }
            if r.is_finite() {
                l.set_orientation(mint_q(r), NOW);
                self.pose.1 = r.normalize();
            }
        }
        self.listener_entity = listener.map(|(e, _)| e);
        self.occlusion_mask = listener.map_or(u32::MAX, |(_, l)| l.occlusion_mask);
        let hrtf = listener.is_some_and(|(_, l)| l.spatialization == Spatialization::Hrtf);
        // The reverb where the listener is (none without one).
        let reverb = match listener {
            Some(_) => reverb_at(scene, self.pose.0),
            None => ReverbMix::default(),
        };
        self.apply_reverb(reverb);
        if hrtf != self.hrtf {
            self.hrtf = hrtf;
            let placed = self
                .sources
                .values_mut()
                .filter_map(|s| s.track.as_mut())
                .chain(
                    self.one_shots
                        .iter_mut()
                        .filter_map(|(p, _)| p.as_mut().map(|p| &mut p.0)),
                );
            for p in placed {
                p.control.set_hrtf(hrtf);
                p.track
                    .set_spatialization_strength(if hrtf { 0.0 } else { PANNING }, QUICK);
            }
        }
        // Sources: new ones, changed ones, and those gone.
        let mut seen: HashSet<Entity> = HashSet::new();
        for e in scene.active_with::<AudioSource>() {
            let Some(s) = scene.get::<AudioSource>(e) else {
                continue;
            };
            if !s.enabled {
                continue;
            }
            seen.insert(e);
            let at = scene.global_matrix(e).transform_point3(Vec3::ZERO);
            let applied = Applied::of(&s);
            let fresh = !self.sources.contains_key(&e);
            let remake = self.sources.get(&e).is_some_and(|x| {
                x.clip != s.clip.0
                    || x.applied.spatial != applied.spatial
                    || x.applied.distances != applied.distances
                    || x.applied.streaming != applied.streaming
                    || x.applied.bus != applied.bus
            });
            // Its clip the same (a new bus, other distances): it goes on from where it was,
            // on its new track, paused if it was.
            let carry_on = remake
                .then(|| self.sources.get(&e))
                .flatten()
                .filter(|x| x.clip == s.clip.0)
                .and_then(|x| {
                    let h = x.sound.as_ref()?;
                    match h.state() {
                        PlaybackState::Stopped | PlaybackState::Stopping => None,
                        PlaybackState::Paused | PlaybackState::Pausing => {
                            Some((h.position(), true))
                        }
                        _ => Some((h.position(), false)),
                    }
                });
            if remake {
                self.stop_source(e);
            }
            if fresh || remake {
                let track = if applied.spatial {
                    self.spatial_track(at, &applied)
                } else {
                    None
                };
                self.sources.insert(
                    e,
                    Source {
                        clip: s.clip.0.clone(),
                        track,
                        sound: None,
                        applied: applied.clone(),
                        // Going on, at the volume a script faded it to.
                        fade: match carry_on {
                            Some(_) => self.sources.get(&e).map_or(1.0, |s| s.fade),
                            None => 1.0,
                        },
                        fade_ends: None,
                        length: 0.0,
                        // A script's settings outlast a change of clip.
                        params: self
                            .sources
                            .get(&e)
                            .map(|s| s.params.clone())
                            .unwrap_or_default(),
                        synth: None,
                        waiting: false,
                        // As muffled as it was (another bus, other distances).
                        hidden: self.sources.get(&e).map_or(0.0, |s| s.hidden),
                        muffled: self.sources.get(&e).map_or(0.0, |s| s.muffled),
                    },
                );
                // Play on start: when the source first appears (not when its clip changes).
                if fresh && s.play_on_start {
                    self.play(e, clips);
                }
                if let Some((at, paused)) = carry_on {
                    self.play_from(e, clips, QUICK.duration.as_secs_f32());
                    if let Some(h) = self.sources.get_mut(&e).and_then(|s| s.sound.as_mut()) {
                        h.seek_to(at);
                        if paused {
                            h.pause(true);
                        }
                    }
                }
            }
            let Some(src) = self.sources.get_mut(&e) else {
                continue;
            };
            if let Some(t) = src.track.as_mut()
                && at.is_finite()
            {
                t.track.set_position(mint(at), NOW);
                t.control.set_direction(towards(self.pose, at));
            }
            if src.applied != applied {
                let looping_changed = src.applied.looping != applied.looping;
                if src.applied.reverb_send != applied.reverb_send
                    && let (Some(t), Some(r)) = (src.track.as_mut(), self.reverb.as_ref())
                {
                    let _ = t
                        .track
                        .set_send(r.send.id(), decibels(applied.reverb_send), QUICK);
                }
                // A new volume: at once, or by when the fade going on ends (which goes on
                // to its share of the new volume). Nothing else touches the volume.
                let volume = (src.applied.volume != applied.volume).then(|| {
                    let left = src
                        .fade_ends
                        .map(|end| end.saturating_duration_since(Instant::now()));
                    match left {
                        Some(left) if left > QUICK.duration => Tween {
                            duration: left,
                            ..QUICK
                        },
                        _ => QUICK,
                    }
                });
                if let Some(h) = src.sound.as_mut() {
                    h.apply(&applied, src.fade, volume, looping_changed);
                }
                src.applied = applied;
            }
        }
        let gone: Vec<Entity> = self
            .sources
            .keys()
            .filter(|e| !seen.contains(e))
            .copied()
            .collect();
        for e in gone {
            self.stop_source(e);
            self.sources.remove(&e);
        }
        self.reload_synths(clips);
        for c in commands {
            self.run(scene, c, clips);
        }
        self.one_shots
            .retain(|(_, h)| h.state() != PlaybackState::Stopped);
        // Placed one-shots stay where they are, the listener moves round them.
        for (p, _) in &self.one_shots {
            if let Some((p, at)) = p {
                p.control.set_direction(towards(self.pose, *at));
            }
        }
    }

    /// Synths whose file changed: read again, and those playing started again from it.
    fn reload_synths(&mut self, clips: &mut ClipSource) {
        let mut changed = Vec::new();
        for (&e, s) in &self.sources {
            let Some(was) = &s.synth else {
                continue;
            };
            if let Some(now) = clips(&s.clip)
                && !Arc::ptr_eq(&now, was)
                && now.as_slice() != was.as_slice()
            {
                changed.push((e, s.clip.clone(), now));
            }
        }
        for (e, clip, now) in changed {
            self.clips.remove(&clip);
            // Playing, or waiting for its file to be mended.
            let playing = self.is_playing(e) || self.sources.get(&e).is_some_and(|s| s.waiting);
            self.stop_source(e);
            if let Some(s) = self.sources.get_mut(&e) {
                // Watched still: a broken file mended plays again.
                s.synth = Some(now);
            }
            if playing {
                self.play(e, clips);
                let failed = !self.is_playing(e);
                if let Some(s) = self.sources.get_mut(&e) {
                    s.waiting = failed;
                }
            }
        }
    }

    /// A track for a sound placed at `at`, heard from the listener as it hears (binaurally or
    /// panned).
    fn spatial_track(&mut self, at: Vec3, applied: &Applied) -> Option<Placed> {
        let ((min, max), bus) = (applied.distances, applied.bus);
        let listener = self.listener.as_ref()?.id();
        let send = self.reverb.as_ref().map(|r| r.send.id());
        let at = if at.is_finite() { at } else { Vec3::ZERO };
        let control = SpatialControl::new();
        control.set_hrtf(self.hrtf);
        control.set_direction(towards(self.pose, at));
        let group = match self.buses.get_mut(&bus) {
            Some(b) => &mut b.track,
            None => self.group.as_mut()?,
        };
        let mut builder = SpatialTrackBuilder::new()
            .distances((min, max))
            .spatialization_strength(if self.hrtf { 0.0 } else { PANNING })
            .with_effect(SpatialEffectBuilder(control.clone()))
            .persist_until_sounds_finish(true);
        // Heard through the reverb zones' reverb too.
        if let Some(send) = send {
            builder = builder.with_send(send, decibels(applied.reverb_send));
        }
        let track = group
            .add_spatial_sub_track(listener, mint(at), builder)
            .ok()?;
        Some(Placed { track, control })
    }

    /// The track a bus's sounds play on.
    fn bus_track(&mut self, bus: AudioBus) -> Option<&mut TrackHandle> {
        match self.buses.contains_key(&bus) {
            true => self.buses.get_mut(&bus).map(|b| &mut b.track),
            false => self.group.as_mut(),
        }
    }

    /// Plays `e`'s source from the start (stopping what it played).
    fn play(&mut self, e: Entity, clips: &mut ClipSource) {
        self.play_from(e, clips, 0.0);
    }

    /// Plays `e`'s source from the start, rising from silence over `fade_in` seconds.
    fn play_from(&mut self, e: Entity, clips: &mut ClipSource, fade_in_seconds: f32) {
        let Some((clip, applied)) = self
            .sources
            .get(&e)
            .map(|s| (s.clip.clone(), s.applied.clone()))
        else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        if applied.streaming {
            // Decoded as it plays, from the file's bytes.
            let Some(bytes) = (!clip.is_empty()).then(|| clips(&clip)).flatten() else {
                return;
            };
            // A synth is made as it plays anyway.
            if synth::is_synth(&bytes) {
                return self.play_clip(e, &clip, &applied, clips, fade_in_seconds);
            }
            let data = match StreamingSoundData::from_cursor(Cursor::new(Bytes(bytes))) {
                Ok(d) => d,
                Err(e) => {
                    self.warn(format!("An audio clip ({clip}) can't be read: {e}"));
                    return;
                }
            };
            let fade = self.sources.get(&e).map_or(1.0, |s| s.fade);
            let fade_in = (fade_in_seconds > 0.0).then(|| over(fade_in_seconds));
            let length = data.duration().as_secs_f64();
            let data = data
                .volume(decibels(applied.volume * fade))
                .playback_rate(f64::from(applied.pitch))
                .fade_in_tween(fade_in);
            let data = if applied.looping {
                data.loop_region(..)
            } else {
                data
            };
            let Some(mut src) = self.sources.remove(&e) else {
                return;
            };
            if let Some(h) = src.sound.as_mut() {
                h.stop();
            }
            // It starts at its fade's share, no fade going on.
            src.fade_ends = None;
            src.sound = match src.track.as_mut() {
                Some(t) => t.track.play(data).ok(),
                None => self.bus_track(applied.bus).and_then(|g| g.play(data).ok()),
            }
            .map(Playing::Stream);
            src.length = length;
            self.sources.insert(e, src);
            return;
        }
        self.play_clip(e, &clip, &applied, clips, fade_in_seconds);
    }

    /// Plays `e`'s source's clip (decoded beforehand) or synth.
    fn play_clip(
        &mut self,
        e: Entity,
        clip: &str,
        applied: &Applied,
        clips: &mut ClipSource,
        fade_in: f32,
    ) {
        let Some(data) = self.clip(clip, clips) else {
            return;
        };
        let Some(mut src) = self.sources.remove(&e) else {
            return;
        };
        let mut a = applied.clone();
        a.volume *= src.fade;
        src.length = data.length();
        if let Some(h) = src.sound.as_mut() {
            h.stop();
        }
        // It starts at its fade's share, no fade going on.
        src.fade_ends = None;
        src.sound = match data {
            Clip::Recorded(data) => {
                src.synth = None;
                let sound =
                    Self::sound(*data, &a).fade_in_tween((fade_in > 0.0).then(|| over(fade_in)));
                match src.track.as_mut() {
                    Some(t) => t.track.play(sound).ok(),
                    None => self.bus_track(applied.bus).and_then(|g| g.play(sound).ok()),
                }
                .map(Playing::Static)
            }
            Clip::Synth(program, bytes) => {
                src.synth = Some(bytes);
                let data = synth_data(program, &a, &src.params).fade_in(fade_in);
                match src.track.as_mut() {
                    Some(t) => t.track.play(data).ok(),
                    None => self.bus_track(applied.bus).and_then(|g| g.play(data).ok()),
                }
                .map(Playing::Synth)
            }
        };
        self.sources.insert(e, src);
    }

    fn stop_source(&mut self, e: Entity) {
        if let Some(s) = self.sources.get_mut(&e) {
            s.waiting = false;
            if let Some(h) = s.sound.as_mut() {
                h.stop();
            }
        }
    }

    fn run(&mut self, scene: &Scene, c: AudioCommand, clips: &mut ClipSource) {
        let entity = |id: &EntityId| scene.entity(*id);
        match c {
            AudioCommand::Play(id) => {
                if let Some(e) = entity(&id) {
                    self.play(e, clips);
                }
            }
            AudioCommand::Stop(id) => {
                if let Some(e) = entity(&id) {
                    self.stop_source(e);
                }
            }
            AudioCommand::FadeIn(id, seconds) => {
                if let Some(e) = entity(&id) {
                    if let Some(s) = self.sources.get_mut(&e) {
                        s.fade = 1.0;
                    }
                    self.play_from(e, clips, seconds);
                }
            }
            AudioCommand::Fade {
                id,
                to,
                seconds,
                stop,
            } => {
                let Some(s) = entity(&id).and_then(|e| self.sources.get_mut(&e)) else {
                    return;
                };
                let volume = s.applied.volume;
                if let Some(h) = s.sound.as_mut() {
                    if stop {
                        h.stop_over(over(seconds));
                    } else {
                        h.volume_over(volume * finite(to, 0.0).max(0.0), over(seconds));
                    }
                }
                // Stopped by a fade: the next play is at its volume again.
                s.fade = if stop { 1.0 } else { finite(to, 0.0).max(0.0) };
                s.fade_ends = (!stop).then(|| Instant::now() + over(seconds).duration);
            }
            AudioCommand::Bus {
                bus,
                volume,
                seconds,
            } => {
                if let Some(b) = self.buses.get_mut(&bus) {
                    b.track
                        .set_volume(decibels(finite(volume, 0.0).clamp(0.0, 1.0)), over(seconds));
                }
            }
            AudioCommand::BusFilter {
                bus,
                filter,
                cutoff,
                resonance,
                seconds,
            } => {
                if let Some(b) = self.buses.get_mut(&bus) {
                    let t = over(seconds);
                    let cutoff = f64::from(finite(cutoff, 20_000.0).clamp(10.0, 20_000.0));
                    let resonance = f64::from(finite(resonance, 0.0).clamp(0.0, 1.0));
                    let (on, off) = match filter {
                        BusFilter::Off => {
                            b.low_pass.set_mix(Mix::DRY, t);
                            b.high_pass.set_mix(Mix::DRY, t);
                            return;
                        }
                        BusFilter::LowPass => (&mut b.low_pass, &mut b.high_pass),
                        BusFilter::HighPass => (&mut b.high_pass, &mut b.low_pass),
                    };
                    on.set_cutoff(cutoff, t);
                    on.set_resonance(resonance, t);
                    on.set_mix(Mix::WET, t);
                    off.set_mix(Mix::DRY, t);
                }
            }
            AudioCommand::BusReverb {
                bus,
                mix,
                room,
                damping,
                seconds,
            } => {
                if let Some(b) = self.buses.get_mut(&bus) {
                    let t = over(seconds);
                    b.reverb.set_mix(Mix(finite(mix, 0.0).clamp(0.0, 1.0)), t);
                    b.reverb
                        .set_feedback(f64::from(finite(room, 0.0).clamp(0.0, 0.98)), t);
                    b.reverb
                        .set_damping(f64::from(finite(damping, 0.0).clamp(0.0, 1.0)), t);
                }
            }
            AudioCommand::Seek(id, seconds) => {
                if let Some(h) = entity(&id)
                    .and_then(|e| self.sources.get_mut(&e))
                    .and_then(|s| s.sound.as_mut())
                {
                    h.seek_to(f64::from(finite(seconds, 0.0).max(0.0)));
                }
            }
            AudioCommand::Pause(id) | AudioCommand::Resume(id) => {
                let pause = matches!(c, AudioCommand::Pause(_));
                if let Some(h) = entity(&id)
                    .and_then(|e| self.sources.get_mut(&e))
                    .and_then(|s| s.sound.as_mut())
                {
                    h.pause(pause);
                }
            }
            AudioCommand::SetParam { id, name, value } => {
                let Some(s) = entity(&id).and_then(|e| self.sources.get_mut(&e)) else {
                    return;
                };
                match s.params.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, v)) => *v = value,
                    None => s.params.push((name.clone(), value)),
                }
                let known = match s.sound.as_ref().and_then(Playing::synth) {
                    Some(h) => h.set(&name, value),
                    None => match self.clips.get(&s.clip) {
                        Some(Some(Clip::Synth(p, _))) => p.param(&name).is_some(),
                        _ => true,
                    },
                };
                if !known {
                    let clip = s.clip.clone();
                    self.warn(format!("The synth {clip} has no parameter \"{name}\""));
                }
            }
            AudioCommand::Trigger { id, name } => {
                let Some(s) = entity(&id).and_then(|e| self.sources.get(&e)) else {
                    return;
                };
                if let Some(h) = s.sound.as_ref().and_then(Playing::synth)
                    && !h.finished()
                    && !h.trigger(&name)
                {
                    let clip = s.clip.clone();
                    self.warn(format!("The synth {clip} has no event \"{name}\""));
                }
            }
            AudioCommand::OneShot {
                clip,
                from,
                at,
                volume,
                pitch,
                params,
            } => {
                let source = from
                    .and_then(|id| entity(&id))
                    .and_then(|e| scene.get::<AudioSource>(e).map(|s| (e, s)));
                let mut applied = source.as_ref().map_or(
                    Applied {
                        volume: 1.0,
                        pitch: 1.0,
                        looping: false,
                        spatial: at.is_some(),
                        distances: (1.0, 50.0),
                        streaming: false,
                        bus: AudioBus::Effects,
                        occlusion: None,
                        reverb_send: 1.0,
                    },
                    |(_, s)| Applied::of(s),
                );
                applied.looping = false;
                applied.volume *= finite(volume, 0.0).clamp(0.0, 1.0);
                applied.pitch =
                    (applied.pitch * finite(pitch, 1.0).clamp(0.05, 8.0)).clamp(0.05, 8.0);
                let place = at.or_else(|| {
                    source
                        .as_ref()
                        .filter(|(_, s)| s.spatial)
                        .map(|(e, _)| scene.global_matrix(*e).transform_point3(Vec3::ZERO))
                });
                let Some(data) = self.clip(&clip, clips) else {
                    return;
                };
                if let Clip::Synth(p, _) = &data
                    && p.length().is_none()
                {
                    // Played once, it would never end.
                    self.warn(format!(
                        "The synth {clip} has no length: it can only play from an Audio Source"
                    ));
                    return;
                }
                let mut track = place.and_then(|p| {
                    let t = self.spatial_track(p, &applied)?;
                    Some((t, p))
                });
                // From a muffled source: as muffled (it stays so while it plays).
                let muffled = source
                    .as_ref()
                    .and_then(|(e, _)| self.sources.get(e))
                    .and_then(|s| Some(s.muffled * s.applied.occlusion?));
                if let (Some((t, _)), Some(m)) = (&track, muffled) {
                    t.control.set_occlusion(m);
                }
                let handle = match data {
                    Clip::Recorded(data) => {
                        let sound = Self::sound(*data, &applied);
                        match track.as_mut() {
                            Some((t, _)) => t.track.play(sound).ok(),
                            None => self.bus_track(applied.bus).and_then(|g| g.play(sound).ok()),
                        }
                        .map(Playing::Static)
                    }
                    Clip::Synth(program, _) => {
                        let sound = synth_data(program, &applied, &params);
                        match track.as_mut() {
                            Some((t, _)) => t.track.play(sound).ok(),
                            None => self.bus_track(applied.bus).and_then(|g| g.play(sound).ok()),
                        }
                        .map(Playing::Synth)
                    }
                };
                if let Some(h) = handle {
                    self.one_shots.push((track, h));
                }
            }
        }
    }

    /// Occlusion, once a frame after [`update`](Audio::update): rays from the listener to the
    /// spatial sources that ask for it (*Occlusion* on, playing, within their reach) through
    /// the physics world (`blocked`; colliders on the listener's occlusion layers, but for
    /// those of the source, of the listener and of the bodies they're on). Each source's
    /// share of blocked rays is how hidden it is; it glides there over `dt` seconds and is
    /// heard so (muffled and quieter). Past 64 rays a frame (16 sources) sources take turns,
    /// so many cost no more.
    pub fn occlude(&mut self, scene: &Scene, dt: f32, blocked: &mut Blocked) {
        let listener = self.listener_entity.filter(|&e| scene.contains(e));
        let ear = self.pose.0;
        let mut wanting: Vec<Entity> = match listener {
            Some(_) => self
                .sources
                .iter()
                .filter(|(_, s)| s.applied.occlusion.is_some() && s.track.is_some())
                .filter(|&(&e, s)| {
                    let at = scene.global_matrix(e).transform_point3(Vec3::ZERO);
                    self.is_playing(e) && at.distance(ear) < s.applied.distances.1
                })
                .map(|(&e, _)| e)
                .collect(),
            None => Vec::new(),
        };
        wanting.sort_by_key(|e| e.to_bits());
        let turns = (OCCLUSION_BUDGET / OCCLUSION_RAYS).max(1);
        let start = self.occlusion_turn % wanting.len().max(1);
        let mut cast = Vec::with_capacity(turns.min(wanting.len()));
        for i in 0..turns.min(wanting.len()) {
            if let Some(&e) = wanting.get((start + i) % wanting.len()) {
                cast.push(e);
            }
        }
        self.occlusion_turn = start + cast.len();
        if let Some(listener) = listener {
            let bodies = |e: Entity| body_of(scene, e);
            let listener_body = bodies(listener);
            for e in cast {
                let at = scene.global_matrix(e).transform_point3(Vec3::ZERO);
                let source_body = bodies(e);
                // A collider of the source's or the listener's own (theirs, under them, or of
                // the body they're on) doesn't hide one from the other.
                let skip = |hit: Entity| {
                    scene.is_ancestor(e, hit)
                        || scene.is_ancestor(listener, hit)
                        || bodies(hit)
                            .is_some_and(|b| Some(b) == source_body || Some(b) == listener_body)
                };
                let hits = around(ear, at, OCCLUSION_SPREAD)
                    .into_iter()
                    .filter(|&p| blocked(ear, p, self.occlusion_mask, &skip))
                    .count();
                if let Some(s) = self.sources.get_mut(&e) {
                    s.hidden = hits as f32 / OCCLUSION_RAYS as f32;
                }
            }
        }
        let share = 1.0 - (-finite(dt, 0.0).max(0.0) / OCCLUSION_SECONDS).exp();
        for s in self.sources.values_mut() {
            if s.applied.occlusion.is_none() || listener.is_none() {
                s.hidden = 0.0;
            }
            s.muffled += (s.hidden - s.muffled) * share;
            if let Some(t) = &s.track {
                t.control
                    .set_occlusion(s.muffled * s.applied.occlusion.unwrap_or(0.0));
            }
        }
    }

    /// How muffled `e`'s source is now: 0 (clear) to its occlusion strength (hidden).
    pub fn occlusion(&self, e: Entity) -> f32 {
        self.sources
            .get(&e)
            .and_then(|s| s.track.as_ref())
            .map_or(0.0, |t| t.control.occlusion())
    }

    /// Whether `e`'s source plays now (paused or stopped: no).
    pub fn is_playing(&self, e: Entity) -> bool {
        self.sources
            .get(&e)
            .and_then(|s| s.sound.as_ref())
            .is_some_and(|h| {
                matches!(
                    h.state(),
                    PlaybackState::Playing
                        | PlaybackState::Resuming
                        | PlaybackState::WaitingToResume
                )
            })
    }

    /// The entities whose source plays now, by id: what scripts read as `is_playing`.
    pub fn playing_in(&self, scene: &Scene) -> HashSet<EntityId> {
        self.sources
            .keys()
            .filter(|&&e| self.is_playing(e))
            .map(|&e| scene.id(e))
            .collect()
    }

    /// Where `e`'s source is in its clip, in seconds (for tests).
    #[cfg(test)]
    fn position(&self, e: Entity) -> Option<f64> {
        Some(self.sources.get(&e)?.sound.as_ref()?.position())
    }

    /// Where each playing (or paused) source is in its clip, and how long the clip is, in
    /// seconds, by id: what scripts read as `time` and `length`.
    pub fn times_in(&self, scene: &Scene) -> HashMap<EntityId, (f64, f64)> {
        self.sources
            .iter()
            .filter_map(|(&e, s)| {
                let h = s.sound.as_ref()?;
                (!matches!(h.state(), PlaybackState::Stopped))
                    .then(|| (scene.id(e), (h.position(), s.length)))
            })
            .collect()
    }

    /// One-shot sounds still playing.
    pub fn one_shots(&self) -> usize {
        self.one_shots.len()
    }

    /// Pauses every sound (the editor's pause) or lets them go on.
    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        if let Some(g) = self.group.as_mut() {
            if paused {
                g.pause(QUICK);
            } else {
                g.resume(QUICK);
            }
        }
    }

    /// Time's scale: while it's 0 (a pause menu) the buses that follow time (effects,
    /// voices) are paused; music and the interface go on.
    pub fn set_time_scale(&mut self, scale: f32) {
        let frozen = scale <= 0.0;
        if frozen == self.frozen {
            return;
        }
        self.frozen = frozen;
        for (bus, b) in &mut self.buses {
            if bus.follows_time() {
                if frozen {
                    b.track.pause(QUICK);
                } else {
                    b.track.resume(QUICK);
                }
            }
        }
    }

    /// Whether time standing still paused the buses that follow it.
    pub fn frozen(&self) -> bool {
        self.frozen
    }

    /// The game's overall volume, 0 to 1.
    pub fn set_volume(&mut self, v: f32) {
        let v = finite(v, 0.0).clamp(0.0, 1.0);
        if let Some(g) = self.group.as_mut() {
            g.set_volume(decibels(v), QUICK);
        }
        // The reverb's return doesn't go through the group: it follows on its own.
        if v != self.volume {
            self.volume = v;
            if let Some(r) = self.reverb.as_mut() {
                r.send.set_volume(decibels(r.mix.wet * v), QUICK);
            }
        }
    }

    /// The reverb spatial sounds are heard with, as the reverb zones round the listener
    /// last made it.
    pub fn reverb(&self) -> ReverbMix {
        self.reverb
            .as_ref()
            .map_or_else(ReverbMix::default, |r| r.mix)
    }

    /// The reverb at the listener's place, reached over a moment.
    fn apply_reverb(&mut self, mix: ReverbMix) {
        let volume = self.volume;
        let Some(r) = self.reverb.as_mut() else {
            return;
        };
        // Out of every zone: the echoes fade as they were (not cut short by a smaller room).
        let mix = if mix.wet <= 0.0 {
            ReverbMix { wet: 0.0, ..r.mix }
        } else {
            mix
        };
        if r.mix.close_to(&mix) {
            return;
        }
        r.mix = mix;
        r.effect
            .set_feedback(f64::from(mix.room.clamp(0.0, 0.98)), REVERB_GLIDE);
        r.effect
            .set_damping(f64::from(mix.damping.clamp(0.0, 1.0)), REVERB_GLIDE);
        r.send
            .set_volume(decibels(mix.wet.clamp(0.0, 1.0) * volume), REVERB_GLIDE);
    }

    /// Leaving `scene` for another (call it before the change): stops its sounds and
    /// forgets its sources, but for those of entities that live on (`Scene.dont_destroy`),
    /// which go on in the next scene. Clips the last scene didn't play are let go.
    pub fn reset(&mut self, scene: &Scene) {
        let used = std::mem::take(&mut self.clips_used);
        for (e, mut s) in std::mem::take(&mut self.sources) {
            if scene.contains(e) && scene.has::<umbara_scene::Persistent>(scene.root_of(e)) {
                // Its clip is the next scene's too.
                self.clips_used.insert(s.clip.clone());
                self.moving.push((scene.id(e), s));
            } else if let Some(h) = s.sound.as_mut() {
                h.stop();
            }
        }
        self.clips
            .retain(|guid, _| used.contains(guid) || self.clips_used.contains(guid));
        for (_, h) in &mut self.one_shots {
            h.stop();
        }
        self.one_shots.clear();
    }
}

/// A clip's shape for drawing: its loudest sample in each of a number of equal slices.
#[derive(Clone, Debug, PartialEq)]
pub struct Waveform {
    /// 0 to 1, one per slice.
    pub peaks: Vec<f32>,
    pub seconds: f64,
    pub sample_rate: u32,
}

/// How long a synth that plays until it's stopped is drawn, and goes round in a preview, in
/// seconds.
pub const SYNTH_PREVIEW_SECONDS: f64 = 2.0;
const SYNTH_PREVIEW_RATE: u32 = 22_050;

/// A synth's file, read and checked; `clips` gives the recorded clips it plays (by GUID).
pub fn read_synth(bytes: &[u8], clips: &mut ClipSource) -> Result<Arc<Program>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "a synth's file is text".to_owned())?;
    let mut samples = |g: &str| {
        let bytes = clips(g)?;
        let d = StaticSoundData::from_cursor(Cursor::new(bytes.as_ref().clone())).ok()?;
        Some(mono(&d))
    };
    Program::parse(text, &mut samples).map(Arc::new)
}

/// Decodes a clip's file and sums it up in `slices` peaks.
pub fn waveform(bytes: &[u8], slices: usize) -> Result<Waveform, String> {
    waveform_with(bytes, slices, &mut |_| None)
}

/// [`waveform`], for synths that play recorded clips too (`clips` gives them by GUID). A synth
/// is drawn as it starts, with its parameters as they begin: its length, or
/// [`SYNTH_PREVIEW_SECONDS`].
pub fn waveform_with(
    bytes: &[u8],
    slices: usize,
    clips: &mut ClipSource,
) -> Result<Waveform, String> {
    let slices = slices.max(1);
    let peaks_of = |levels: &[f32]| -> Vec<f32> {
        let per = levels.len().div_ceil(slices).max(1);
        levels
            .chunks(per)
            .map(|c| c.iter().fold(0.0f32, |m, v| m.max(*v)).min(1.0))
            .collect()
    };
    if synth::is_synth(bytes) {
        let p = read_synth(bytes, clips)?;
        let seconds = p.length().map_or(SYNTH_PREVIEW_SECONDS, f64::from);
        let levels: Vec<f32> = synth::Voice::new(p)
            .render(SYNTH_PREVIEW_RATE, seconds as f32)
            .iter()
            .map(|v| v.abs())
            .collect();
        return Ok(Waveform {
            peaks: peaks_of(&levels),
            seconds,
            sample_rate: SYNTH_PREVIEW_RATE,
        });
    }
    let data =
        StaticSoundData::from_cursor(Cursor::new(bytes.to_vec())).map_err(|e| e.to_string())?;
    let levels: Vec<f32> = data
        .frames
        .iter()
        .map(|f| f.left.abs().max(f.right.abs()))
        .collect();
    Ok(Waveform {
        peaks: peaks_of(&levels),
        seconds: data.duration().as_secs_f64(),
        sample_rate: data.sample_rate,
    })
}

/// Clips played on their own, as the editor previews them: not spatial, not part of a game.
/// The sound device is opened on the first [`play`](ClipPreview::play).
pub struct ClipPreview<B: Backend = DefaultBackend> {
    manager: Option<AudioManager<B>>,
    settings: Option<AudioManagerSettings<B>>,
    playing: Option<Playing>,
    /// It plays a synth that plays until it's stopped.
    endless: bool,
}

impl Default for ClipPreview<DefaultBackend> {
    fn default() -> Self {
        ClipPreview::with_settings(AudioManagerSettings::default())
    }
}

impl<B: Backend> ClipPreview<B>
where
    B::Error: std::fmt::Debug,
{
    pub fn with_settings(settings: AudioManagerSettings<B>) -> Self {
        ClipPreview {
            manager: None,
            settings: Some(settings),
            playing: None,
            endless: false,
        }
    }

    /// Plays a clip's file from the start (stopping what played).
    pub fn play(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.play_with(bytes, &mut |_| None)
    }

    /// [`play`](ClipPreview::play), for synths that play recorded clips too (`clips` gives
    /// them by GUID). A synth that plays until it's stopped does.
    pub fn play_with(&mut self, bytes: &[u8], clips: &mut ClipSource) -> Result<(), String> {
        self.stop();
        if self.manager.is_none() {
            let settings = self.settings.take().ok_or("No sound")?;
            self.manager =
                Some(AudioManager::<B>::new(settings).map_err(|e| format!("No sound: {e:?}"))?);
        }
        if synth::is_synth(bytes) {
            let p = read_synth(bytes, clips)?;
            self.endless = p.length().is_none();
            let Some(m) = &mut self.manager else {
                return Err("No sound".to_owned());
            };
            let h = m
                .play(SynthData::new(p))
                .map_err(|_| "No sound".to_owned())?;
            self.playing = Some(Playing::Synth(h));
            return Ok(());
        }
        self.endless = false;
        let data =
            StaticSoundData::from_cursor(Cursor::new(bytes.to_vec())).map_err(|e| e.to_string())?;
        let Some(m) = &mut self.manager else {
            return Err("No sound".to_owned());
        };
        self.playing = Some(Playing::Static(m.play(data).map_err(|e| e.to_string())?));
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(mut h) = self.playing.take() {
            h.stop();
        }
    }

    /// Where the clip plays, in seconds; `None` when nothing does. A synth that plays until
    /// it's stopped goes round its drawing's [`SYNTH_PREVIEW_SECONDS`].
    pub fn position(&self) -> Option<f64> {
        let h = self.playing.as_ref()?;
        let at = h.position();
        matches!(h.state(), PlaybackState::Playing).then(|| {
            if self.endless {
                at.rem_euclid(SYNTH_PREVIEW_SECONDS)
            } else {
                at
            }
        })
    }

    pub fn backend_mut(&mut self) -> Option<&mut B> {
        self.manager.as_mut().map(AudioManager::backend_mut)
    }
}

impl<B: Backend> Drop for ClipPreview<B> {
    fn drop(&mut self) {
        if let Some(mut h) = self.playing.take() {
            h.stop();
        }
    }
}

#[cfg(test)]
mod tests;
