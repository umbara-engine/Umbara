//! Particles: sparks, smoke, flashes, dust. A [`ParticleSystem`] (saved with the scene) says
//! how they're born, move, change and look. The particles themselves live on the GPU (each
//! view simulates and draws its own); what runs here is the emitter: [`Particles`] (not saved:
//! the run's) knows where the system is in its cycle and counts the particles born (by its
//! rate, its bursts and scripts' emits), which the renderer then makes. [`step_all`] moves
//! every system's emitter on by a time step: the game's runtime calls it each frame, the
//! editor too outside Play (so effects show as they're made).

use std::collections::VecDeque;

use bevy_reflect::Reflect;
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::components::{Color, MeshRef, TextureRef};
use crate::{Entity, Scene};

/// Where new particles start, in the system's own space (its forward is -Z).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum EmitShape {
    /// At its centre, off in every direction.
    Point,
    /// In a ball of *radius*, out from its centre.
    #[default]
    Sphere,
    /// In the top half of a ball (+Y), up and out.
    Hemisphere,
    /// From a disc of *radius*, forward (-Z) within *angle* degrees of straight ahead: a
    /// muzzle flash, a jet.
    Cone,
    /// Anywhere in a box of *box size*, in every direction.
    Box,
}

/// How particles mix with what's behind them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ParticleBlend {
    /// Over it, by their opacity: smoke, dust, debris.
    #[default]
    Alpha,
    /// Added to it (brighter, never darker): fire, sparks, flashes, magic.
    Additive,
}

/// How each particle is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum ParticleRender {
    /// A square facing the eye, turned by its rotation.
    #[default]
    Billboard,
    /// Stretched along the way it moves (by *stretch* times its speed): sparks, rain, tracers.
    Stretched,
    /// A mesh (*mesh*) each, as large as its size, tumbling by its spin: debris, leaves.
    Mesh,
}

/// So many particles at once, `time` seconds into the system's cycle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
pub struct Burst {
    pub time: f32,
    pub count: u32,
}

/// A point of a curve over a particle's life: at `time` (0 born, 1 dying), `value`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct CurveKey {
    pub time: f32,
    pub value: f32,
}

/// A point of a gradient over a particle's life: at `time`, its colour and opacity.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct GradientKey {
    pub time: f32,
    pub color: Color,
    pub opacity: f32,
}

impl Default for GradientKey {
    fn default() -> Self {
        GradientKey {
            time: 0.0,
            color: Color::WHITE,
            opacity: 1.0,
        }
    }
}

/// How a texture sheet's frames are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum SheetMode {
    /// All of them over a particle's life.
    #[default]
    OverLifetime,
    /// So many a second, round again (*fps*).
    Fps,
}

/// The texture as a grid of frames (*columns* × *rows*, left to right, top to bottom) shown
/// in turn: flames, smoke, explosions.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct TextureSheet {
    pub enabled: bool,
    pub columns: u32,
    pub rows: u32,
    pub mode: SheetMode,
    pub fps: f32,
    /// Each particle starts at a frame of its own.
    pub random_start: bool,
}

impl Default for TextureSheet {
    fn default() -> Self {
        TextureSheet {
            enabled: false,
            columns: 4,
            rows: 4,
            mode: SheetMode::OverLifetime,
            fps: 24.0,
            random_start: false,
        }
    }
}

/// Particles swirled about: smoke curling, embers drifting.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticleNoise {
    pub enabled: bool,
    /// How hard it pushes (meters a second, each second).
    pub strength: f32,
    /// How small its swirls are (higher: tighter).
    pub frequency: f32,
    /// How fast the swirls change.
    pub scroll_speed: f32,
}

impl Default for ParticleNoise {
    fn default() -> Self {
        ParticleNoise {
            enabled: false,
            strength: 1.0,
            frequency: 0.5,
            scroll_speed: 0.5,
        }
    }
}

/// Particles bouncing off what the camera sees (the surfaces drawn on screen: cheap, and
/// only those in view).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticleCollision {
    pub enabled: bool,
    /// Of the speed into the surface, how much comes back (0: none, 1: all).
    pub bounce: f32,
    /// Of the speed along it, how much is lost each touch.
    pub dampen: f32,
    /// Of its lifetime, how much a particle loses each touch.
    pub lifetime_loss: f32,
    /// Dies as it touches (sparks that go out, rain).
    pub kill: bool,
}

impl Default for ParticleCollision {
    fn default() -> Self {
        ParticleCollision {
            enabled: false,
            bounce: 0.4,
            dampen: 0.2,
            lifetime_loss: 0.0,
            kill: false,
        }
    }
}

/// A ribbon behind each particle, through where it was: tracers, comet tails, magic.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticleTrails {
    pub enabled: bool,
    /// Seconds of its way it shows.
    pub length: f32,
    /// How wide, as a share of the particle's size (narrowing to nothing at its end).
    pub width: f32,
    /// Points along it (more: smoother, 2 to 32).
    pub points: u32,
}

impl Default for ParticleTrails {
    fn default() -> Self {
        ParticleTrails {
            enabled: false,
            length: 0.3,
            width: 1.0,
            points: 8,
        }
    }
}

/// When a sub-emitter gets its particles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum SubEmitOn {
    /// Where each particle dies (fireworks, sparks into smoke).
    #[default]
    Death,
    /// Where each touches something (collision on): splashes, debris.
    Collision,
}

/// Another system (the first child with a Particle System) gets particles where this one's
/// die or touch something.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct SubEmitter {
    pub enabled: bool,
    pub on: SubEmitOn,
    /// Particles it gets each time.
    pub count: u32,
}

impl Default for SubEmitter {
    fn default() -> Self {
        SubEmitter {
            enabled: false,
            on: SubEmitOn::Death,
            count: 5,
        }
    }
}

/// A particle system: how its particles are born, move, change over their life and look.
/// Sizes and speeds are in meters; random values fall between their min and max.
#[derive(Clone, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticleSystem {
    pub enabled: bool,
    /// Starts emitting as the game (or the scene in the editor) starts; else when a script
    /// plays it.
    pub play_on_start: bool,
    /// Its cycle starts again when it ends; else it stops emitting then.
    pub looping: bool,
    /// Seconds a cycle lasts (bursts are timed within it).
    pub duration: f32,
    /// At most this many alive (new ones take the oldest's place).
    pub max_particles: u32,
    /// Particles born each second while it plays.
    pub rate: f32,
    pub bursts: Vec<Burst>,
    pub shape: EmitShape,
    /// The sphere's, hemisphere's or cone's base's radius.
    pub radius: f32,
    /// The cone's opening from its axis, in degrees.
    pub angle: f32,
    pub box_size: Vec3,
    /// Seconds each lives.
    pub lifetime_min: f32,
    pub lifetime_max: f32,
    /// How fast each leaves, along the shape's direction.
    pub speed_min: f32,
    pub speed_max: f32,
    /// Its size as it's born.
    pub size_min: f32,
    pub size_max: f32,
    /// Its size when it dies, as a share of its first (0: shrinks to nothing; 2: doubles).
    /// *Size Over Life*, when it has points, takes its place.
    pub end_size: f32,
    /// Its size over its life, as a share of its first: points of a line (time 0 to 1).
    pub size_over_life: Vec<CurveKey>,
    /// Its colour as it's born and as it dies (in between, mixed).
    pub color: Color,
    pub end_color: Color,
    /// Its opacity as it's born and as it dies.
    pub opacity: f32,
    pub end_opacity: f32,
    /// Its colour and opacity over its life (time 0 to 1); when it has points, instead of
    /// the above.
    pub color_over_life: Vec<GradientKey>,
    /// Colour multiplied by this (over 1: brighter than white, for bloom to catch).
    pub intensity: f32,
    /// Gravity's pull on them: 0 none, 1 as a falling stone, below 0 rising.
    pub gravity: f32,
    /// How quickly they slow down (1: a share of their speed a second).
    pub drag: f32,
    /// Spin, degrees a second (random between its min and max), from a random start.
    pub spin_min: f32,
    pub spin_max: f32,
    /// Once born, they stay where they are in the world when the system moves (smoke behind
    /// a car); else they move with it (a flame on a torch).
    pub world_space: bool,
    pub noise: ParticleNoise,
    pub collision: ParticleCollision,
    pub trails: ParticleTrails,
    pub sub_emitter: SubEmitter,
    pub blend: ParticleBlend,
    pub render: ParticleRender,
    /// Stretched: how long a particle is drawn for each meter a second of its speed.
    pub stretch: f32,
    /// Mesh: the mesh each particle is.
    pub mesh: MeshRef,
    /// Its picture (white: a soft round dot when there's none).
    pub texture: TextureRef,
    pub texture_sheet: TextureSheet,
}

impl Default for ParticleSystem {
    fn default() -> Self {
        ParticleSystem {
            enabled: true,
            play_on_start: true,
            looping: true,
            duration: 5.0,
            max_particles: 1000,
            rate: 10.0,
            bursts: Vec::new(),
            shape: EmitShape::Sphere,
            radius: 0.25,
            angle: 25.0,
            box_size: Vec3::ONE,
            lifetime_min: 1.0,
            lifetime_max: 2.0,
            speed_min: 0.5,
            speed_max: 1.5,
            size_min: 0.2,
            size_max: 0.3,
            end_size: 1.0,
            size_over_life: Vec::new(),
            color: Color::WHITE,
            end_color: Color::WHITE,
            opacity: 1.0,
            end_opacity: 0.0,
            color_over_life: Vec::new(),
            intensity: 1.0,
            gravity: 0.0,
            drag: 0.0,
            spin_min: 0.0,
            spin_max: 0.0,
            world_space: true,
            noise: ParticleNoise::default(),
            collision: ParticleCollision::default(),
            trails: ParticleTrails::default(),
            sub_emitter: SubEmitter::default(),
            blend: ParticleBlend::Alpha,
            render: ParticleRender::Billboard,
            stretch: 0.05,
            mesh: MeshRef::new("builtin:cube"),
            texture: TextureRef::default(),
            texture_sheet: TextureSheet::default(),
        }
    }
}

impl ParticleSystem {
    /// Its size over a particle's life (a share of its first) at `t` (0 to 1).
    pub fn size_at(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if self.size_over_life.is_empty() {
            return 1.0 + (self.end_size - 1.0) * t;
        }
        curve(&self.size_over_life, t, |k| k.time, |k| k.value)
    }

    /// Its colour (as stored, times intensity) and opacity at `t` (0 to 1) of a life.
    pub fn color_at(&self, t: f32) -> (Color, f32) {
        let t = t.clamp(0.0, 1.0);
        let (c, a) = if self.color_over_life.is_empty() {
            let mix = |a: f32, b: f32| a + (b - a) * t;
            (
                Color::rgb(
                    mix(self.color.r, self.end_color.r),
                    mix(self.color.g, self.end_color.g),
                    mix(self.color.b, self.end_color.b),
                ),
                mix(self.opacity, self.end_opacity),
            )
        } else {
            let k = &self.color_over_life;
            (
                Color::rgb(
                    curve(k, t, |k| k.time, |k| k.color.r),
                    curve(k, t, |k| k.time, |k| k.color.g),
                    curve(k, t, |k| k.time, |k| k.color.b),
                ),
                curve(k, t, |k| k.time, |k| k.opacity),
            )
        };
        let k = self.intensity.max(0.0);
        (Color::rgb(c.r * k, c.g * k, c.b * k), a.clamp(0.0, 1.0))
    }
}

/// A piecewise-linear curve through `keys` (by time), at `t`; before the first and after the
/// last, theirs.
fn curve<K>(keys: &[K], t: f32, time: impl Fn(&K) -> f32, value: impl Fn(&K) -> f32) -> f32 {
    let mut sorted: Vec<&K> = keys.iter().collect();
    sorted.sort_by(|a, b| time(a).total_cmp(&time(b)));
    let (Some(first), Some(last)) = (sorted.first(), sorted.last()) else {
        return 0.0;
    };
    if t <= time(first) {
        return value(first);
    }
    for w in sorted.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t <= time(b) {
            let span = (time(b) - time(a)).max(1e-6);
            return value(a) + (value(b) - value(a)) * (t - time(a)) / span;
        }
    }
    value(last)
}

/// What a script's emission sets for the particles it makes (the rest as the system says).
/// Positions and velocities are in the world; the colour (sRGB) and opacity multiply the
/// system's over their life.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EmitParams {
    pub position: Option<Vec3>,
    pub velocity: Option<Vec3>,
    pub color: Option<(Color, f32)>,
    pub size: Option<f32>,
    pub lifetime: Option<f32>,
}

/// Particles a script emitted with parameters: the first one's number, how many.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Emission {
    /// When: the emitter's seconds of running (`Particles::run_time`).
    pub time: f64,
    pub first: u64,
    pub count: u32,
    pub params: EmitParams,
}

/// The emissions with parameters kept for the GPU (the newest).
pub const MAX_EMISSIONS: usize = 16;

/// A system's emitter as it runs (not saved): where it is in its cycle, whether it's
/// emitting, how many it made (the GPU makes them) and how many of those are alive.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Particles {
    pub playing: bool,
    /// Seconds into the cycle.
    pub time: f32,
    /// Seconds it has run in all (the renderer moves its particles on by as much).
    pub run_time: f64,
    /// Particles born since it started (each numbered by when: the GPU draws its randoms
    /// from that number, the same ones `alive` counts with).
    pub born: u64,
    /// Bumped when its particles are cleared.
    pub generation: u32,
    /// Its random numbers' seed.
    pub seed: u32,
    /// The world's gravity (as the last step had it).
    pub gravity: Vec3,
    /// Part-particles owed by the rate.
    owed: f32,
    started: bool,
    /// When those born die, oldest first (at most its max).
    deaths: VecDeque<f64>,
    /// Paused: time stands still for it (its particles too).
    pub paused: bool,
    /// Scripts' emissions with parameters, the newest last.
    pub emissions: Vec<Emission>,
    /// It was emitting or had particles alive at the last step (to tell when it stops).
    busy: bool,
}

impl Particles {
    fn new(seed: u32) -> Particles {
        Particles {
            seed,
            ..Default::default()
        }
    }

    /// Starts emitting from the beginning of the cycle.
    pub fn play(&mut self) {
        self.started = true;
        self.playing = true;
        self.time = 0.0;
        self.owed = 0.0;
    }

    /// Stops emitting; those alive live out their lives.
    pub fn stop(&mut self) {
        self.started = true;
        self.playing = false;
    }

    /// Forgets those alive.
    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.deaths.clear();
    }

    /// How many are alive (of those the emitter made: a sub-emitter's, and those killed by
    /// collisions, aren't counted).
    pub fn alive(&self) -> usize {
        self.deaths.iter().filter(|&&d| d > self.run_time).count()
    }

    /// `n` new particles of `s`.
    pub fn emit(&mut self, s: &ParticleSystem, n: u32) {
        let max = s.max_particles.clamp(1, 65_536);
        for _ in 0..n.min(max) {
            let life = lifetime(self.seed, self.born as u32, s.lifetime_min, s.lifetime_max);
            self.deaths.push_back(self.run_time + f64::from(life));
            self.born += 1;
            // New ones take the oldest's place.
            if self.deaths.len() > max as usize {
                self.deaths.pop_front();
            }
        }
    }

    /// `n` particles now with `p` (where they start, how they go, their colour…).
    pub fn emit_with(&mut self, s: &ParticleSystem, n: u32, p: EmitParams) {
        let max = s.max_particles.clamp(1, 65_536);
        let n = n.min(max);
        if n == 0 {
            return;
        }
        let first = self.born;
        for _ in 0..n {
            let life = p.lifetime.map_or_else(
                || lifetime(self.seed, self.born as u32, s.lifetime_min, s.lifetime_max),
                |l| l.max(1e-3),
            );
            self.deaths.push_back(self.run_time + f64::from(life));
            self.born += 1;
            if self.deaths.len() > max as usize {
                self.deaths.pop_front();
            }
        }
        self.emissions.push(Emission {
            time: self.run_time,
            first,
            count: n,
            params: p,
        });
        if self.emissions.len() > MAX_EMISSIONS {
            self.emissions.remove(0);
        }
    }

    /// Whether it stopped at this step: it was emitting or had particles alive, and has
    /// neither now (a system that ran its course, or was stopped and faded away).
    fn just_stopped(&mut self) -> bool {
        let busy = self.playing || self.alive() > 0;
        let stopped = self.busy && !busy;
        self.busy = busy;
        stopped
    }

    /// `dt` seconds on: what's born (by rate and bursts).
    pub fn step(&mut self, s: &ParticleSystem, dt: f32) {
        if !self.started {
            self.started = true;
            self.playing = s.play_on_start;
        }
        if self.paused {
            return;
        }
        let dt = dt.max(0.0);
        self.run_time += f64::from(dt);
        if !self.playing {
            return;
        }
        // Born: by the rate, and the bursts this step passes.
        let before = self.time;
        self.time += dt;
        self.owed += s.rate.max(0.0) * dt;
        let n = self.owed.floor();
        self.owed -= n;
        let mut count = n as u32;
        let duration = s.duration.max(1e-3);
        for b in &s.bursts {
            if (before <= b.time && b.time < self.time)
                || (before == 0.0 && b.time <= 0.0 && self.time > 0.0)
            {
                count += b.count;
            }
        }
        self.emit(s, count);
        if self.time >= duration {
            if s.looping {
                self.time -= duration;
                // Bursts at the start of the next cycle.
                for b in &s.bursts {
                    if b.time < self.time {
                        self.emit(s, b.count);
                    }
                }
            } else {
                self.playing = false;
            }
        }
    }
}

/// A particle's lifetime, as the GPU gives particle `number` of a system seeded `seed`: the
/// same hash (PCG) and the same steps as `particle_common.wgsl`.
pub fn lifetime(seed: u32, number: u32, min: f32, max: f32) -> f32 {
    let h = pcg(seed ^ pcg(number));
    let r = (pcg(h.wrapping_add(0x9e37_79b9)) >> 8) as f32 / 16_777_216.0;
    (min + (max - min) * r).max(1e-3)
}

fn pcg(v: u32) -> u32 {
    let s = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

/// A system's seed: from where it is in the scene, so each has numbers of its own and the
/// same each run.
fn seed_of(e: Entity) -> u32 {
    let b = e.to_bits().get();
    pcg((b as u32) ^ pcg((b >> 32) as u32))
}

/// Every enabled particle system on an active entity, its emitter `dt` seconds on (its state
/// made the first time; gone from entities that no longer have a system). `gravity` is the
/// world's.
pub fn step_all(scene: &mut Scene, dt: f32, gravity: Vec3) -> Vec<Entity> {
    let mut stopped = Vec::new();
    let mut systems: Vec<(Entity, ParticleSystem)> = Vec::new();
    for e in scene.active_with::<ParticleSystem>() {
        if let Some(s) = scene.get::<ParticleSystem>(e)
            && s.enabled
        {
            systems.push((e, s));
        }
    }
    // State left on entities whose system went.
    let stale: Vec<Entity> = scene
        .world()
        .query::<(Entity, &Particles)>()
        .iter()
        .map(|(e, _)| e)
        .filter(|e| scene.get_ref::<ParticleSystem>(*e).is_none())
        .collect();
    for e in stale {
        let _ = scene.world_mut().remove_one::<Particles>(e);
    }
    for (e, s) in systems {
        let mut state = scene
            .get::<Particles>(e)
            .unwrap_or_else(|| Particles::new(seed_of(e)));
        state.gravity = gravity;
        state.step(&s, dt);
        if state.just_stopped() {
            stopped.push(e);
        }
        scene.insert(e, state);
    }
    stopped
}

/// The emitter of `e`'s system, running (made if it has none yet).
pub fn state_mut(scene: &mut Scene, e: Entity) -> Option<hecs::RefMut<'_, Particles>> {
    scene.get_ref::<ParticleSystem>(e)?;
    if scene.get_ref::<Particles>(e).is_none() {
        scene.insert(e, Particles::new(seed_of(e)));
    }
    scene.world().get::<&mut Particles>(e).ok()
}

/// `n` particles from `e`'s system now with `p` (as a script asks).
pub fn emit_with(scene: &mut Scene, e: Entity, n: u32, p: EmitParams) {
    let Some(s) = scene.get::<ParticleSystem>(e) else {
        return;
    };
    if let Some(mut st) = state_mut(scene, e) {
        st.emit_with(&s, n, p);
    }
}

/// `n` particles from `e`'s system now (as a script asks).
pub fn emit(scene: &mut Scene, e: Entity, n: u32) {
    let Some(s) = scene.get::<ParticleSystem>(e) else {
        return;
    };
    if let Some(mut st) = state_mut(scene, e) {
        st.emit(&s, n);
    }
}

/// The system a sub-emitter gives particles to: `e`'s first child with a Particle System.
pub fn sub_emitter_of(scene: &Scene, e: Entity) -> Option<Entity> {
    scene
        .children(e)
        .iter()
        .copied()
        .find(|&c| scene.get_ref::<ParticleSystem>(c).is_some())
}

/// A rotation turning +Z to `d` (for drawing).
pub fn facing(d: Vec3) -> Quat {
    Quat::from_rotation_arc(Vec3::Z, d.normalize_or(Vec3::Z))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::Transform;

    /// Born by the rate and at bursts, counted alive until their life ends, the cycle round
    /// again.
    #[test]
    fn emitters_count_births_and_the_living() {
        let s = ParticleSystem {
            rate: 10.0,
            duration: 1.0,
            lifetime_min: 1.0,
            lifetime_max: 1.0,
            bursts: vec![Burst {
                time: 0.5,
                count: 5,
            }],
            ..Default::default()
        };
        let mut p = Particles::new(3);
        // Steps of 1/16 s (exact, so the half second is): 5 by the rate, the burst at 0.5
        // not yet.
        for _ in 0..8 {
            p.step(&s, 0.0625);
        }
        assert_eq!(p.born, 5);
        p.step(&s, 0.0625);
        assert_eq!(p.born, 5 + 5, "the burst came (the rate owes 0.625 of one)");
        assert_eq!(p.alive(), 10);
        // A second later, the first are gone; it still plays (looping).
        for _ in 0..16 {
            p.step(&s, 0.0625);
        }
        // Those of the first half second are gone; those since (the rate's, the next
        // cycle's burst) aren't.
        assert_eq!(
            p.alive(),
            p.born as usize - 10,
            "{} of {}",
            p.alive(),
            p.born
        );
        assert!(p.playing);
        // Stopped: no more born; cleared: none alive, a new generation for the GPU.
        p.stop();
        let born = p.born;
        p.step(&s, 0.5);
        assert_eq!(p.born, born);
        let g = p.generation;
        p.clear();
        assert_eq!((p.alive(), p.generation), (0, g + 1));
    }

    #[test]
    fn at_most_max_are_alive() {
        let s = ParticleSystem {
            rate: 0.0,
            max_particles: 10,
            lifetime_min: 5.0,
            lifetime_max: 5.0,
            ..Default::default()
        };
        let mut p = Particles::new(1);
        p.step(&s, 0.1);
        p.emit(&s, 25);
        assert_eq!(p.alive(), 10, "new ones take the oldest's place");
        assert_eq!(
            p.born, 10,
            "a burst bigger than the system makes only what fits"
        );
    }

    #[test]
    fn particles_change_over_their_life() {
        let mut s = ParticleSystem {
            end_size: 3.0,
            color: Color::rgb(1.0, 0.0, 0.0),
            end_color: Color::rgb(0.0, 0.0, 1.0),
            opacity: 1.0,
            end_opacity: 0.0,
            intensity: 2.0,
            ..Default::default()
        };
        assert!((s.size_at(0.5) - 2.0).abs() < 1e-5);
        let (c, a) = s.color_at(0.5);
        assert!((c.r - 1.0).abs() < 1e-5 && (c.b - 1.0).abs() < 1e-5 && (a - 0.5).abs() < 1e-5);
        // Curves and gradients, when they have points, instead.
        s.size_over_life = vec![
            CurveKey {
                time: 0.0,
                value: 0.0,
            },
            CurveKey {
                time: 0.2,
                value: 1.0,
            },
            CurveKey {
                time: 1.0,
                value: 0.5,
            },
        ];
        assert!((s.size_at(0.1) - 0.5).abs() < 1e-5);
        assert!((s.size_at(0.6) - 0.75).abs() < 1e-5);
        s.color_over_life = vec![
            GradientKey {
                time: 0.0,
                color: Color::WHITE,
                opacity: 0.0,
            },
            GradientKey {
                time: 1.0,
                color: Color::rgb(0.0, 1.0, 0.0),
                opacity: 1.0,
            },
        ];
        let (c, a) = s.color_at(0.25);
        assert!(
            (c.r - 1.5).abs() < 1e-5 && (c.g - 2.0).abs() < 1e-5,
            "{c:?}"
        );
        assert!((a - 0.25).abs() < 1e-5);
    }

    #[test]
    fn scenes_run_their_systems_the_same_each_run() {
        let make = || {
            let mut scene = Scene::new("t");
            let e = scene.spawn("Sparks", None);
            scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 2.0, 0.0)));
            scene.insert(
                e,
                ParticleSystem {
                    rate: 20.0,
                    ..Default::default()
                },
            );
            let sub = scene.spawn("Smoke", Some(e));
            scene.insert(sub, ParticleSystem::default());
            (scene, e, sub)
        };
        let (mut a, e, sub) = make();
        for _ in 0..30 {
            step_all(&mut a, 1.0 / 30.0, Vec3::new(0.0, -9.81, 0.0));
        }
        let n = a.get::<Particles>(e).map_or(0, |p| p.born);
        assert!((18..=21).contains(&n), "{n}");
        emit(&mut a, e, 7);
        assert_eq!(a.get::<Particles>(e).map_or(0, |p| p.born), n + 7);
        let (mut b, f, _) = make();
        for _ in 0..30 {
            step_all(&mut b, 1.0 / 30.0, Vec3::new(0.0, -9.81, 0.0));
        }
        emit(&mut b, f, 7);
        assert_eq!(
            a.get::<Particles>(e),
            b.get::<Particles>(f),
            "the same each run"
        );
        assert_ne!(
            a.get::<Particles>(e).map(|p| p.seed),
            a.get::<Particles>(sub).map(|p| p.seed),
            "numbers of its own"
        );
        assert_eq!(sub_emitter_of(&a, e), Some(sub));
        // Not saved with the scene.
        assert!(!a.to_ron().unwrap_or_default().contains("Particles("));
        // Gone with the system.
        a.world_mut().remove_one::<ParticleSystem>(e).ok();
        step_all(&mut a, 0.1, Vec3::ZERO);
        assert!(a.get::<Particles>(e).is_none());
    }

    #[test]
    fn lifetimes_spread_between_min_and_max() {
        let all: Vec<f32> = (0..200).map(|n| lifetime(9, n, 1.0, 3.0)).collect();
        assert!(all.iter().all(|l| (1.0..=3.0).contains(l)));
        let mean = all.iter().sum::<f32>() / all.len() as f32;
        assert!((mean - 2.0).abs() < 0.2, "{mean}");
    }
}
