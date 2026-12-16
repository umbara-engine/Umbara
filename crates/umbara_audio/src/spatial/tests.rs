use super::*;
use kira::info::MockInfoBuilder;

const RATE: u32 = 48_000;
const BLOCK: usize = 128;

fn effect(control: &Arc<SpatialControl>) -> SpatialEffect {
    let mut e = SpatialEffect::new(control.clone());
    e.init(RATE, BLOCK);
    e
}

/// Runs `input` (one channel, sent to both) through `e` a block at a time, as kira does,
/// calling `between` before each block (with the block's first sample's index).
fn render(
    e: &mut SpatialEffect,
    input: &[f32],
    between: &mut dyn FnMut(usize),
) -> (Vec<f32>, Vec<f32>) {
    let info = MockInfoBuilder::new().build();
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for (b, chunk) in input.chunks(BLOCK).enumerate() {
        between(b * BLOCK);
        e.on_start_processing();
        let mut frames: Vec<Frame> = chunk.iter().map(|&v| Frame::from_mono(v)).collect();
        e.process(&mut frames, 1.0 / f64::from(RATE), &info);
        left.extend(frames.iter().map(|f| f.left));
        right.extend(frames.iter().map(|f| f.right));
    }
    (left, right)
}

fn sine(hz: f32, seconds: f32) -> Vec<f32> {
    let n = (RATE as f32 * seconds) as usize;
    (0..n)
        .map(|i| (i as f32 / RATE as f32 * hz * TAU).sin())
        .collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}

/// The biggest jump between two samples in a row: a click stands out as one far bigger than
/// the wave's own.
fn largest_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()))
}

/// A sound on the listener's right, heard binaurally: the left ear hears it later (by about
/// 0.6 ms, round the head) and duller (its highs in the head's shadow); the lows reach both
/// alike.
#[test]
fn the_far_ear_hears_later_and_duller() {
    let control = SpatialControl::new();
    control.set_hrtf(true);
    control.set_direction(Vec3::X);
    let mut e = effect(&control);
    let mut click = vec![0.0; 2048];
    click[256] = 1.0;
    let (left, right) = render(&mut e, &click, &mut |_| {});
    let onset = |x: &[f32]| x.iter().position(|v| v.abs() > 0.02).unwrap_or(usize::MAX);
    let (l, r) = (onset(&left), onset(&right));
    assert!(r <= 257, "the near ear at once: {r}");
    let late = l.saturating_sub(r) as f32 / RATE as f32 * 1000.0;
    assert!(late > 0.5 && late < 0.75, "the far ear {late} ms later");

    let level = |hz: f32| {
        let mut e = effect(&control);
        let (left, right) = render(&mut e, &sine(hz, 0.25), &mut |_| {});
        // Past the first block, settled.
        (rms(&left[2048..]), rms(&right[2048..]))
    };
    let (l, r) = level(6000.0);
    assert!(r > l * 4.0, "highs: the near ear {r}, the far one {l}");
    let (l, r) = level(100.0);
    assert!(r < l * 1.3 && l < r * 1.3, "lows alike: {r}, {l}");
    // On the left, the other way round.
    control.set_direction(Vec3::NEG_X);
    let (l, r) = level(6000.0);
    assert!(l > r * 4.0, "highs from the left: {l}, {r}");
}

/// Sources ahead and behind sound alike to each ear's timing but differ in their highs (the
/// pinna's echoes), and one ahead reaches both ears at once.
#[test]
fn ahead_and_behind_differ_by_the_pinna() {
    let control = SpatialControl::new();
    control.set_hrtf(true);
    let spectrum = |d: Vec3| {
        control.set_direction(d);
        let mut e = effect(&control);
        let (left, right) = render(&mut e, &sine(7000.0, 0.2), &mut |_| {});
        (rms(&left[2048..]), rms(&right[2048..]))
    };
    let (al, ar) = spectrum(Vec3::NEG_Z);
    assert!(
        (al - ar).abs() < 1e-3,
        "ahead: both ears alike ({al}, {ar})"
    );
    let (bl, _) = spectrum(Vec3::Z);
    assert!(
        (al - bl).abs() > al * 0.05,
        "behind sounds otherwise: {al} ahead, {bl} behind"
    );
}

/// A source jumping from one side to the other (and getting muffled at once) is heard
/// gliding there: no jump in the wave bigger than the wave's own steps.
#[test]
fn changes_glide_without_clicks() {
    let control = SpatialControl::new();
    control.set_hrtf(true);
    control.set_direction(Vec3::X);
    let mut e = effect(&control);
    let tone = sine(300.0, 0.6);
    let (left, right) = render(&mut e, &tone, &mut |at| {
        if at == 9600 {
            control.set_direction(Vec3::NEG_X);
        }
        if at == 19200 {
            control.set_occlusion(1.0);
        }
    });
    // The wave's own largest step, settled on the right before the jump.
    let own = largest_step(&right[2048..9600]);
    for (name, x) in [("left", &left), ("right", &right)] {
        let step = largest_step(&x[2048..]);
        assert!(
            step < own * 1.5,
            "{name}: a step of {step} (the wave's: {own})"
        );
    }
    // It got there.
    let quiet = rms(&left[left.len() - 4800..]);
    let loud = rms(&left[9600 + 4800..19200]);
    assert!(quiet < loud * 0.5, "muffled: {loud} → {quiet}");
}

/// Occlusion takes the highs away and turns the sound down; clear, with panning, the sound
/// goes through untouched.
#[test]
fn occlusion_muffles_and_clear_sounds_pass_untouched() {
    let control = SpatialControl::new();
    let mut seed = 1u32;
    let noise: Vec<f32> = (0..9600)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0
        })
        .collect();
    let mut e = effect(&control);
    let (clear, right) = render(&mut e, &noise, &mut |_| {});
    for ((a, b), c) in clear.iter().zip(&right).zip(&noise) {
        assert!((a - c).abs() < 1e-6 && (b - c).abs() < 1e-6, "{a} {b} {c}");
    }
    control.set_occlusion(1.0);
    let mut e = effect(&control);
    let (muffled, _) = render(&mut e, &noise, &mut |_| {});
    let highs = |x: &[f32]| rms(&x.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>());
    assert!(rms(&muffled) < rms(&clear) * 0.5, "quieter");
    assert!(highs(&muffled) < highs(&clear) * 0.1, "duller");
    assert_eq!(occlusion_cutoff(0.0, 48_000.0), f32::INFINITY);
    assert!((occlusion_cutoff(1.0, 48_000.0) - OCCLUDED_CUTOFF).abs() < 1.0);
    let half = occlusion_cutoff(0.5, 48_000.0);
    assert!(half > 1000.0 && half < 8000.0, "{half}");
    assert!((occlusion_gain(1.0) - 0.251).abs() < 0.01);
}

/// Directions come back as they were set (to well under a degree), and whole: one changing
/// while the audio thread reads it is never read half old, half new.
#[test]
fn directions_are_read_whole() {
    let control = SpatialControl::new();
    for d in [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
        Vec3::new(0.3, -0.5, 0.8),
        Vec3::new(-0.7, 0.1, -0.2),
        Vec3::new(1.0, 1.0, -1.0),
    ] {
        control.set_direction(d);
        let got = control.direction();
        assert!(got.dot(d.normalize()) > 0.99999, "{d} -> {got}");
    }
    control.set_direction(Vec3::ZERO);
    assert!(control.direction().dot(Vec3::NEG_Z) > 0.99999);
    let writer = {
        let control = control.clone();
        std::thread::spawn(move || {
            for i in 0..200_000 {
                control.set_direction(if i % 2 == 0 { Vec3::X } else { Vec3::NEG_Z });
            }
        })
    };
    let mut torn = 0;
    while !writer.is_finished() {
        let d = control.direction();
        if d.dot(Vec3::X) < 0.9999 && d.dot(Vec3::NEG_Z) < 0.9999 {
            torn += 1;
        }
    }
    let _ = writer.join();
    assert_eq!(torn, 0, "read half of one direction and half of another");
}
