//! What a spatial source's own track does to its sound before kira places it: muffles it when
//! something stands between it and the listener (occlusion) and, for headphones, renders it
//! binaurally (HRTF) instead of kira's left/right panning.
//!
//! The binaural rendering is a structural model of a head after Brown and Duda ("A Structural
//! Model for Binaural Sound Synthesis", 1998), not measured responses:
//!
//! - **Interaural time difference**: each ear hears the sound later the further round the head
//!   it is from the source (Woodworth's formula, up to about 0.66 ms for the far ear), read
//!   from a delay line between samples (a fractional delay), so it glides as the source moves.
//! - **Head shadow**: a first-order filter per ear that lifts the highs of the ear facing the
//!   source (up to +6 dB) and takes them from the one in its shadow (down to -20 dB), above
//!   about 1.2 kHz.
//! - **Pinna**: five short echoes (a few hundredths of a millisecond) whose delays follow the
//!   source's elevation and whether it's ahead or behind: the notches that tell up from down.
//! - **Shoulder**: one echo, 0.4 to 1.2 ms late, longer for sounds from above.
//!
//! Every parameter glides to the direction the game last gave over a few milliseconds, sample
//! by sample, so a source jumping from one side to the other is heard sweeping round without a
//! click. The cost per binaural source, per sample: eight reads of a delay line between
//! samples, two first-order filters and two one-pole low-passes, about a hundred
//! floating-point operations, and 4 KiB of state; a source heard with panning only pays for
//! its occlusion filter (a few operations a sample).

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use glam::Vec3;
use kira::Frame;
use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;

/// The head's radius in meters, and the speed of sound in meters a second.
const HEAD_RADIUS: f32 = 0.0875;
const SPEED_OF_SOUND: f32 = 343.0;
/// How far behind the side each ear points (Brown and Duda's ears are 100° from ahead).
const EAR_BACK: f32 = 10.0 * PI / 180.0;
/// Head shadow: the share of highs the far ear keeps where it's least…
const SHADOW_LEAST: f32 = 0.1;
/// …and the angle from the ear where that is.
const SHADOW_ANGLE: f32 = 150.0 * PI / 180.0;
/// The pinna's echoes: their gain, and their delays' terms (A, B, D: samples at 44.1 kHz), as
/// Brown and Duda give them. Their gains are halved: the full comb colours every sound.
const PINNA: [(f32, f32, f32, f32); 5] = [
    (0.5, 1.0, 2.0, 1.0),
    (-1.0, 5.0, 4.0, 0.5),
    (0.5, 5.0, 7.0, 0.5),
    (-0.25, 5.0, 11.0, 0.5),
    (0.25, 5.0, 13.0, 0.5),
];
const PINNA_GAIN: f32 = 0.5;
const SHOULDER_GAIN: f32 = 0.3;
/// The binaural sound's level, about as loud ahead as kira's panning is.
const BINAURAL_GAIN: f32 = 0.75;
/// How long parameters take to glide to a new direction or occlusion (seconds to get most of
/// the way).
const GLIDE_SECONDS: f32 = 0.02;
/// A fully occluded source's cutoff (hertz) and how much quieter it is (decibels).
pub const OCCLUDED_CUTOFF: f32 = 500.0;
pub const OCCLUDED_DECIBELS: f32 = -12.0;
/// The delay lines' length (a power of two): 2.6 ms at 192 kHz, room for the longest delay.
const HISTORY: usize = 512;
const MASK: usize = HISTORY - 1;

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

fn store(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Ordering::Relaxed);
}

/// A unit direction in 32 bits: its octahedral map (the sphere folded onto a square), 16 bits
/// a side (to about a hundredth of a degree).
fn pack_direction(d: Vec3) -> u32 {
    let d = d / (d.x.abs() + d.y.abs() + d.z.abs()).max(1e-20);
    let (mut x, mut y) = (d.x, d.y);
    if d.z < 0.0 {
        // The lower half folded over the upper's corners.
        let sign = |v: f32| if v >= 0.0 { 1.0 } else { -1.0 };
        (x, y) = ((1.0 - d.y.abs()) * sign(d.x), (1.0 - d.x.abs()) * sign(d.y));
    }
    // An even number of steps, so 0 and the axes come back exactly.
    let q = |v: f32| ((v.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65534.0).round() as u32;
    q(x) | (q(y) << 16)
}

fn unpack_direction(bits: u32) -> Vec3 {
    let f = |q: u32| (q & 0xFFFF).min(65534) as f32 / 65534.0 * 2.0 - 1.0;
    let (x, y) = (f(bits), f(bits >> 16));
    let z = 1.0 - x.abs() - y.abs();
    let t = (-z).max(0.0);
    let x = x + if x >= 0.0 { -t } else { t };
    let y = y + if y >= 0.0 { -t } else { t };
    Vec3::new(x, y, z).normalize_or(Vec3::NEG_Z)
}

/// What the game sets on a spatial source's effect, read by the audio thread once a block.
#[derive(Debug)]
pub struct SpatialControl {
    hrtf: AtomicBool,
    /// Where the source is from the listener, in the listener's space (+X right, +Y up, -Z
    /// ahead), of unit length: in one number ([`pack_direction`]), so the audio thread never
    /// reads half of one direction and half of the next.
    direction: AtomicU32,
    /// How muffled it is: 0 (clear) to 1.
    occlusion: AtomicU32,
}

impl SpatialControl {
    /// Heard ahead, with panning, clear.
    pub fn new() -> Arc<SpatialControl> {
        Arc::new(SpatialControl {
            hrtf: AtomicBool::new(false),
            direction: AtomicU32::new(pack_direction(Vec3::NEG_Z)),
            occlusion: AtomicU32::new(0f32.to_bits()),
        })
    }

    /// Binaural (true) or left/right panning by kira (false).
    pub fn set_hrtf(&self, on: bool) {
        self.hrtf.store(on, Ordering::Relaxed);
    }

    pub fn hrtf(&self) -> bool {
        self.hrtf.load(Ordering::Relaxed)
    }

    /// Where the source is from the listener, in the listener's space (any length; none:
    /// ahead).
    pub fn set_direction(&self, d: Vec3) {
        let d = d.normalize_or_zero();
        let d = if d == Vec3::ZERO || !d.is_finite() {
            Vec3::NEG_Z
        } else {
            d
        };
        self.direction.store(pack_direction(d), Ordering::Relaxed);
    }

    pub fn direction(&self) -> Vec3 {
        unpack_direction(self.direction.load(Ordering::Relaxed))
    }

    /// How muffled it is, 0 to 1.
    pub fn set_occlusion(&self, amount: f32) {
        let amount = if amount.is_finite() {
            amount.clamp(0.0, 1.0)
        } else {
            0.0
        };
        store(&self.occlusion, amount);
    }

    pub fn occlusion(&self) -> f32 {
        load(&self.occlusion)
    }
}

/// The cutoff (hertz) of a source muffled by `occlusion` (0 to 1): none (infinite) when clear,
/// [`OCCLUDED_CUTOFF`] when fully occluded, falling evenly in octaves between.
pub fn occlusion_cutoff(occlusion: f32, sample_rate: f32) -> f32 {
    let a = low_pass_share(occlusion, sample_rate);
    if a >= 1.0 {
        return f32::INFINITY;
    }
    -(1.0 - a).ln() * sample_rate / TAU
}

/// The loudness (a share, 0 to 1) of a source muffled by `occlusion` (0 to 1).
pub fn occlusion_gain(occlusion: f32) -> f32 {
    10f32.powf(OCCLUDED_DECIBELS * occlusion.clamp(0.0, 1.0) / 20.0)
}

/// The one-pole low-pass's share of each new sample at `occlusion`: 1 (the sound as it is)
/// when clear, down to that of [`OCCLUDED_CUTOFF`].
fn low_pass_share(occlusion: f32, sample_rate: f32) -> f32 {
    let least = 1.0 - (-TAU * OCCLUDED_CUTOFF / sample_rate.max(1.0)).exp();
    least.max(1e-4).powf(occlusion.clamp(0.0, 1.0))
}

/// Builds the effect a spatial track carries, driven by `control`.
pub struct SpatialEffectBuilder(pub Arc<SpatialControl>);

impl EffectBuilder for SpatialEffectBuilder {
    type Handle = ();

    fn build(self) -> (Box<dyn Effect>, ()) {
        (Box::new(SpatialEffect::new(self.0)), ())
    }
}

/// The effect's parameters, gliding sample by sample to what the control says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Params {
    /// 0: the sound as it came (kira pans it), 1: binaural.
    hrtf: f32,
    /// Occlusion: the loudness, and the low-pass's share of each new sample (1: open).
    gain: f32,
    low: f32,
    /// Each ear's delay (left, right), in samples.
    itd: [f32; 2],
    /// Each ear's head shadow: how much of the highs it keeps (above 1: lifted).
    shadow: [f32; 2],
    /// The pinna's echoes' delays, in samples.
    pinna: [f32; 5],
    /// The shoulder's echo's delay, in samples.
    shoulder: f32,
}

impl Params {
    /// Where the control says the source is, and how muffled, at `rate` samples a second.
    fn of(control: &SpatialControl, rate: f32) -> Params {
        let occlusion = control.occlusion();
        let d = control.direction();
        let mut p = Params {
            hrtf: if control.hrtf() { 1.0 } else { 0.0 },
            gain: occlusion_gain(occlusion),
            low: low_pass_share(occlusion, rate),
            ..Params::default()
        };
        // Each ear: its delay and shadow by its angle to the source.
        let head = HEAD_RADIUS / SPEED_OF_SOUND;
        for (i, side) in [-1.0f32, 1.0].into_iter().enumerate() {
            let ear = Vec3::new(side * EAR_BACK.cos(), 0.0, EAR_BACK.sin());
            let theta = d.dot(ear).clamp(-1.0, 1.0).acos();
            let seconds = if theta < FRAC_PI_2 {
                head * (1.0 - theta.cos())
            } else {
                head * (1.0 + theta - FRAC_PI_2)
            };
            p.itd[i] = seconds * rate;
            p.shadow[i] = (1.0 + SHADOW_LEAST / 2.0)
                + (1.0 - SHADOW_LEAST / 2.0) * (theta / SHADOW_ANGLE * PI).cos();
        }
        // The pinna and shoulder: by how far to the side the source is (its lateral angle),
        // and how far round the head's axis through the ears (0 ahead, a quarter turn above,
        // half a turn behind).
        let lateral = d.x.clamp(-1.0, 1.0).asin();
        let mut polar = d.y.atan2(-d.z);
        if polar < -FRAC_PI_2 {
            polar += TAU;
        }
        let at_44k = rate / 44_100.0;
        for (i, (_, a, b, d)) in PINNA.iter().enumerate() {
            p.pinna[i] = (a * (lateral / 2.0).cos() * (d * (FRAC_PI_2 - polar)).sin() + b) * at_44k;
        }
        let elevation = d.y.clamp(-1.0, 1.0).asin().to_degrees();
        let side = lateral.abs().to_degrees();
        let lift = (elevation - 80.0) * 180.0 / (180.0 + side);
        let ms = 1.2 * (180.0 - side) / 180.0 * (1.0 - 0.00004 * lift * lift);
        p.shoulder = ms.max(0.1) * 0.001 * rate;
        p
    }

    /// A step of `share` of the way to `to`.
    fn glide(&mut self, to: &Params, share: f32) {
        let g = |a: &mut f32, b: f32| *a += (b - *a) * share;
        g(&mut self.hrtf, to.hrtf);
        g(&mut self.gain, to.gain);
        g(&mut self.low, to.low);
        for i in 0..2 {
            g(&mut self.itd[i], to.itd[i]);
            g(&mut self.shadow[i], to.shadow[i]);
        }
        for i in 0..5 {
            g(&mut self.pinna[i], to.pinna[i]);
        }
        g(&mut self.shoulder, to.shoulder);
    }
}

/// A sample `delay` samples (fractional) before the one at `at`.
fn tap(h: &[f32; HISTORY], at: usize, delay: f32) -> f32 {
    let delay = delay.clamp(0.0, (HISTORY - 2) as f32);
    let whole = delay as usize;
    let frac = delay - whole as f32;
    let a = h[(at + HISTORY - whole) & MASK];
    let b = h[(at + HISTORY - whole - 1) & MASK];
    a + (b - a) * frac
}

/// A spatial source's effect (see the module's docs).
pub struct SpatialEffect {
    control: Arc<SpatialControl>,
    rate: f32,
    /// Each sample's share of the way to the targets.
    glide: f32,
    targets: Params,
    now: Params,
    /// Nothing processed yet: the first block starts at the targets.
    fresh: bool,
    /// The occlusion low-passes (two one-poles per channel).
    low: [[f32; 2]; 2],
    /// The head shadow filters' input and output a sample ago, per ear.
    shadow_in: [f32; 2],
    shadow_out: [f32; 2],
    /// The source in one channel, then with its pinna and shoulder echoes.
    mono: [f32; HISTORY],
    shaped: [f32; HISTORY],
    at: usize,
}

impl SpatialEffect {
    pub fn new(control: Arc<SpatialControl>) -> SpatialEffect {
        let mut e = SpatialEffect {
            control,
            rate: 48_000.0,
            glide: 0.0,
            targets: Params::default(),
            now: Params::default(),
            fresh: true,
            low: [[0.0; 2]; 2],
            shadow_in: [0.0; 2],
            shadow_out: [0.0; 2],
            mono: [0.0; HISTORY],
            shaped: [0.0; HISTORY],
            at: 0,
        };
        e.set_rate(48_000);
        e
    }

    fn set_rate(&mut self, rate: u32) {
        self.rate = rate.max(1) as f32;
        self.glide = 1.0 - (-1.0 / (GLIDE_SECONDS * self.rate)).exp();
        self.targets = Params::of(&self.control, self.rate);
    }

    /// The head shadow's filter on ear `i`: y = b0·x + b1·x₋₁ − a1·y₋₁, Brown and Duda's
    /// (α·s + β) / (s + β) through the bilinear transform.
    fn shadow(&mut self, i: usize, x: f32) -> f32 {
        let beta = 2.0 * SPEED_OF_SOUND / HEAD_RADIUS;
        let k = 2.0 * self.rate;
        let alpha = self.now.shadow[i];
        let norm = 1.0 / (beta + k);
        let b0 = (beta + alpha * k) * norm;
        let b1 = (beta - alpha * k) * norm;
        let a1 = (beta - k) * norm;
        let y = b0 * x + b1 * self.shadow_in[i] - a1 * self.shadow_out[i];
        self.shadow_in[i] = x;
        self.shadow_out[i] = y;
        y
    }
}

impl Effect for SpatialEffect {
    fn init(&mut self, sample_rate: u32, _internal_buffer_size: usize) {
        self.set_rate(sample_rate);
    }

    fn on_change_sample_rate(&mut self, sample_rate: u32) {
        self.set_rate(sample_rate);
    }

    fn on_start_processing(&mut self) {
        self.targets = Params::of(&self.control, self.rate);
    }

    fn process(&mut self, input: &mut [Frame], _dt: f64, _info: &Info) {
        if self.fresh {
            self.now = self.targets;
            self.fresh = false;
        }
        let binaural = self.targets.hrtf > 0.0 || self.now.hrtf > 1e-4;
        for frame in input.iter_mut() {
            self.now.glide(&self.targets, self.glide);
            let p = self.now;
            // Occlusion: quieter, its highs taken away.
            let mut out = [frame.left * p.gain, frame.right * p.gain];
            for (x, low) in out.iter_mut().zip(self.low.iter_mut()) {
                low[0] += (*x - low[0]) * p.low;
                low[1] += (low[0] - low[1]) * p.low;
                *x = low[1];
            }
            let at = self.at;
            let mono = (out[0] + out[1]) * 0.5;
            self.mono[at] = mono;
            if binaural {
                let mut shaped = mono + SHOULDER_GAIN * tap(&self.mono, at, p.shoulder);
                for (i, (rho, ..)) in PINNA.iter().enumerate() {
                    shaped += PINNA_GAIN * rho * tap(&self.mono, at, p.pinna[i]);
                }
                self.shaped[at] = shaped;
                for (i, x) in out.iter_mut().enumerate() {
                    let ear = tap(&self.shaped, at, p.itd[i]);
                    let ear = self.shadow(i, ear) * BINAURAL_GAIN;
                    *x += (ear - *x) * p.hrtf;
                }
            } else {
                self.shaped[at] = mono;
            }
            self.at = (at + 1) & MASK;
            frame.left = out[0];
            frame.right = out[1];
        }
    }
}

#[cfg(test)]
mod tests;
