//! The engine's splash, as a built game starts (Build Settings > Splash Screen, on by
//! default), while its first scene loads behind it: on black, the lower crescent of the
//! engine's icon (the lit edge of an eclipse) comes slowly closer out of the dark, stops a
//! moment, then rushes in past the screen's edges; then "MADE WITH UMBARA" fades in, stays
//! (until the scene is ready) and fades out. A soft sound goes with it ([`sound`]).
//!
//! The crescent is the icon's: what of a circle (radius 150, centre at 256, 240 in the
//! icon's 512 units) another as big, 44 units higher, leaves. Drawn as the first circle in
//! white and the second over it in black.

use egui::{Color32, Pos2, Rect, Shape, vec2};

/// Seconds the crescent comes closer (out of the dark), stops, and rushes in.
pub const APPROACH: f32 = 2.6;
pub const HOLD: f32 = 0.4;
pub const RUSH: f32 = 0.5;
/// Black between the crescent and the text.
pub const GAP: f32 = 0.25;
/// The text fading in, staying at least this long (longer while the scene loads), fading out.
pub const TEXT_FADE: f32 = 0.5;
pub const TEXT_HOLD: f32 = 1.0;
/// When the text starts, and when it's fully shown.
pub const TEXT_START: f32 = APPROACH + HOLD + RUSH + GAP;
const SHOWN_UNTIL: f32 = TEXT_START + TEXT_FADE + TEXT_HOLD;
/// The whole splash, in seconds, with nothing to wait for.
pub const LENGTH: f32 = SHOWN_UNTIL + TEXT_FADE;

/// What the text says.
pub const TEXT: &str = "MADE WITH UMBARA";

/// The crescent's width (icon units): between where the two circles cross.
const WIDTH: f32 = 296.76;
/// The circles' radius, and their centres from the crescent's middle (the middle of the box
/// around it: x 256, y 304), in icon units.
const RADIUS: f32 = 150.0;
const LIT_Y: f32 = 240.0 - 304.0;
const SHADOW_Y: f32 = 196.0 - 304.0;
/// Its width as a share of the screen's shorter side: far, at rest, and how many times that
/// it ends.
const FAR: f32 = 0.16;
const NEAR: f32 = 0.3;
const PAST: f32 = 60.0;

/// What the splash shows at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    /// The crescent: its width as a share of the screen's shorter side, how opaque it is.
    Crescent { share: f32, alpha: f32 },
    /// Black.
    Black,
    /// The text, this opaque.
    Text { alpha: f32 },
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// What the splash shows `t` seconds in; `None` once it's over.
pub fn at(t: f32) -> Option<Look> {
    if !(0.0..LENGTH).contains(&t) {
        return None;
    }
    Some(if t < APPROACH {
        // Slowly closer, slower and slower, out of the dark all the way.
        let u = t / APPROACH;
        let ease = 1.0 - (1.0 - u).powi(3);
        Look::Crescent {
            share: FAR + (NEAR - FAR) * ease,
            alpha: smooth(u),
        }
    } else if t < APPROACH + HOLD {
        Look::Crescent {
            share: NEAR,
            alpha: 1.0,
        }
    } else if t < APPROACH + HOLD + RUSH {
        // Faster and faster: its size grows by the same share each moment, more each moment.
        let u = (t - APPROACH - HOLD) / RUSH;
        Look::Crescent {
            share: NEAR * PAST.powf(u * u),
            alpha: 1.0,
        }
    } else if t < TEXT_START {
        Look::Black
    } else if t < TEXT_START + TEXT_FADE {
        Look::Text {
            alpha: smooth((t - TEXT_START) / TEXT_FADE),
        }
    } else if t < SHOWN_UNTIL {
        Look::Text { alpha: 1.0 }
    } else {
        Look::Text {
            alpha: 1.0 - smooth((t - SHOWN_UNTIL) / TEXT_FADE),
        }
    })
}

/// The splash going on: how far in it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Splash {
    t: f32,
}

impl Splash {
    /// `dt` seconds on. While the game isn't `ready` (its scene loading), the text waits,
    /// fully shown, before fading out.
    pub fn step(&mut self, dt: f32, ready: bool) {
        let next = self.t + dt.max(0.0);
        self.t = if ready || self.t > SHOWN_UNTIL {
            next
        } else {
            next.min(SHOWN_UNTIL)
        };
    }

    /// Seconds in.
    pub fn time(&self) -> f32 {
        self.t
    }

    pub fn over(&self) -> bool {
        self.t >= LENGTH
    }

    /// Paints it over `screen`: black, and the crescent or the text in its middle.
    pub fn paint(&self, painter: &egui::Painter, screen: Rect) {
        paint(painter, screen, self.t);
    }
}

/// Paints the splash `t` seconds in over `screen`. Nothing once it's over.
pub fn paint(painter: &egui::Painter, screen: Rect, t: f32) {
    let Some(look) = at(t) else {
        return;
    };
    painter.add(Shape::rect_filled(screen, 0.0, Color32::BLACK));
    let side = screen.width().min(screen.height());
    let middle: Pos2 = screen.center();
    let white =
        |alpha: f32| Color32::from_white_alpha((alpha.clamp(0.0, 1.0) * 255.0).round() as u8);
    match look {
        Look::Crescent { share, alpha } => {
            let units = share * side / WIDTH;
            painter.add(Shape::circle_filled(
                middle + vec2(0.0, LIT_Y * units),
                RADIUS * units,
                white(alpha),
            ));
            painter.add(Shape::circle_filled(
                middle + vec2(0.0, SHADOW_Y * units),
                RADIUS * units,
                Color32::BLACK,
            ));
        }
        Look::Black => {}
        Look::Text { alpha } => {
            let size = (side * 0.03).max(11.0);
            let mut job = egui::text::LayoutJob::default();
            job.append(
                TEXT,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(size),
                    color: white(alpha),
                    extra_letter_spacing: size * 0.35,
                    ..Default::default()
                },
            );
            let galley = painter.layout_job(job);
            let at = middle - galley.size() / 2.0;
            painter.galley(at, galley, white(alpha));
        }
    }
}

/// The splash's sound, a WAV (mono, 16-bit, 44.1 kHz), to play as it starts: a soft, warm
/// chord swelling as the crescent comes out of the dark, a breath of air as it rushes past,
/// and a small bell as the text appears.
pub fn sound() -> Vec<u8> {
    const RATE: u32 = 44_100;
    let seconds = TEXT_START + 2.0;
    let n = (seconds * RATE as f32) as usize;
    let mut samples = Vec::with_capacity(n);
    // Noise for the air (the same every time).
    let mut seed: u32 = 0x9e37_79b9;
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 * 2.0 - 1.0
    };
    let (mut low, mut band) = (0.0f32, 0.0f32);
    let rush_start = APPROACH + HOLD;
    let tau = std::f32::consts::TAU;
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        // The chord: A2, E3, A3, C#4 (a little detuned, warm), in as the crescent fades in,
        // out as it rushes past.
        let swell = smooth(t / APPROACH) * (1.0 - smooth((t - rush_start) / (RUSH + 0.6)));
        let chord: f32 = [(110.0, 1.0), (164.81, 0.7), (220.6, 0.5), (277.2, 0.3)]
            .iter()
            .map(|&(f, a)| a * ((tau * f * t).sin() + 0.5 * (tau * f * 1.003 * t).sin()))
            .sum::<f32>()
            / 3.5;
        // The air: noise through a filter that opens as it rushes, rising and gone.
        let rush = ((t - rush_start + 0.25) / (RUSH + 0.25)).clamp(0.0, 1.0);
        let air_env = smooth(rush * 1.6) * (1.0 - smooth((t - rush_start - RUSH) / 0.35));
        let cutoff = 0.02 + 0.18 * rush * rush;
        let x = noise();
        low += cutoff * (x - low);
        band += cutoff * (low - band);
        let air = (low - band) * 6.0 * air_env;
        // The bell: E5 and B5, struck as the text appears, dying away.
        let since = t - TEXT_START;
        let bell = if since >= 0.0 {
            let env = (since / 0.005).min(1.0) * (-since * 2.2).exp();
            env * (0.6 * (tau * 659.25 * since).sin() + 0.4 * (tau * 987.77 * since).sin())
        } else {
            0.0
        };
        let v = 0.2 * swell * chord + 0.07 * air + 0.16 * bell;
        // In and out without a click.
        let edge = (t / 0.02).min(1.0) * ((seconds - t) / 0.05).clamp(0.0, 1.0);
        samples.push(v * edge);
    }
    // Soft: its loudest moment at 30 % of full scale.
    let peak = samples.iter().fold(0.0f32, |a, s| a.max(s.abs()));
    if peak > 0.0 {
        for s in &mut samples {
            *s *= 0.3 / peak;
        }
    }
    wav(&samples, RATE)
}

/// The splash's sound, playing (silent without a sound device) as long as it's kept.
pub struct SoundPlaying(#[allow(dead_code)] umbara_audio::ClipPreview);

/// Plays the splash's [`sound`].
pub fn play_sound() -> SoundPlaying {
    let mut preview = umbara_audio::ClipPreview::default();
    let _ = preview.play(&sound());
    SoundPlaying(preview)
}

/// Samples (-1 to 1) as a mono 16-bit WAV file.
fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s * i16::MAX as f32) as i16).to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The crescent is the icon's: the icon's path (two arcs of radius 150 between the same
    /// two points) is what the two circles drawn leave, and the box round it is the one
    /// the splash centres.
    #[test]
    fn the_crescent_is_the_icons() {
        let svg = include_str!("../../umbara_editor/assets/app-icon/umbara.svg");
        let Some(d) = svg
            .split(" d=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
        else {
            unreachable!("the icon has a path")
        };
        let numbers: Vec<f32> = d
            .replace(['M', 'A', 'Z'], " ")
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        // M x0 y0, A r r 0 1 0 x1 y1, A r r 0 0 1 x0 y0.
        assert_eq!(numbers.len(), 16, "{d}");
        let (x0, y0, r, x1, y1) = (numbers[0], numbers[1], numbers[2], numbers[7], numbers[8]);
        assert_eq!(
            (r, numbers[9]),
            (RADIUS, RADIUS),
            "both arcs the circles' radius"
        );
        assert_eq!(y0, y1, "the tips level");
        assert!(((x1 - x0) - WIDTH).abs() < 0.01, "as wide: {}", x1 - x0);
        assert!(
            ((x0 + x1) / 2.0 - 256.0).abs() < 0.01,
            "centred across the icon"
        );
        // The circles drawn (centres LIT_Y and SHADOW_Y below the box's middle, 304) cross
        // at the tips.
        let (lit, shadow) = (304.0 + LIT_Y, 304.0 + SHADOW_Y);
        for (cy, name) in [(lit, "lit"), (shadow, "shadow")] {
            let reach = ((x0 - 256.0).powi(2) + (y0 - cy).powi(2)).sqrt();
            assert!(
                (reach - RADIUS).abs() < 0.01,
                "the {name} circle meets the tips"
            );
        }
        // The lit circle's centre below the tips, the shadow's above: a U, its bottom the lit
        // circle's, the box's middle halfway down from the tips.
        assert!(lit > y0 && shadow < y0);
        assert!(((y0 + lit + RADIUS) / 2.0 - 304.0).abs() < 0.01);
    }

    fn crescent(t: f32) -> (f32, f32) {
        match at(t) {
            Some(Look::Crescent { share, alpha }) => (share, alpha),
            other => unreachable!("{t}: {other:?}"),
        }
    }

    /// The crescent comes out of the dark (fully seen only at the end of its approach), closer
    /// ever slower, holds still, then grows ever faster to many times the screen (gone past
    /// its edges); black; then the text fades in, stays and fades out.
    #[test]
    fn the_crescent_comes_closer_waits_rushes_past_and_the_text_follows() {
        assert_eq!(crescent(0.0), (FAR, 0.0), "far and unseen");
        let (_, half) = crescent(APPROACH * 0.5);
        assert!(half > 0.3 && half < 0.7, "half seen half way: {half}");
        let mut last = 0.0;
        let mut steps = Vec::new();
        let mut t = 0.0;
        while t < APPROACH {
            let (s, _) = crescent(t);
            assert!(s >= last, "closer all the time");
            steps.push(s - last);
            last = s;
            t += 0.1;
        }
        assert!(steps[2] > steps[steps.len() - 1], "slower as it comes");
        assert_eq!(crescent(APPROACH + HOLD * 0.5), (NEAR, 1.0), "still");
        let a = crescent(APPROACH + HOLD + RUSH * 0.5).0;
        let b = crescent(APPROACH + HOLD + RUSH * 0.99).0;
        assert!(a > NEAR && b > a * 10.0, "rushing in");
        // Its thin bottom, past the screen's edge.
        assert!((LIT_Y + RADIUS) / WIDTH * b > 2.0, "gone past the screen");
        assert_eq!(at(TEXT_START - GAP * 0.5), Some(Look::Black));
        assert_eq!(at(TEXT_START), Some(Look::Text { alpha: 0.0 }));
        assert_eq!(
            at(TEXT_START + TEXT_FADE + 0.1),
            Some(Look::Text { alpha: 1.0 })
        );
        assert_eq!(at(LENGTH), None, "over");
        assert_eq!(at(-0.1), None);
    }

    /// While the scene loads, the text stays fully shown; once it's ready, the splash ends.
    #[test]
    fn the_text_waits_for_the_scene() {
        let mut s = Splash::default();
        for _ in 0..1000 {
            s.step(0.05, false);
        }
        assert_eq!(s.time(), SHOWN_UNTIL, "waiting, the text shown");
        assert_eq!(at(s.time()), Some(Look::Text { alpha: 1.0 }));
        assert!(!s.over());
        while !s.over() {
            s.step(0.05, true);
        }
        assert!(s.time() < LENGTH + 0.1, "then on to the end");
        // Ready all along: no wait.
        let mut quick = Splash::default();
        let mut frames = 0;
        while !quick.over() {
            quick.step(1.0 / 60.0, true);
            frames += 1;
        }
        assert!((frames as f32 / 60.0 - LENGTH).abs() < 0.05);
    }

    /// The sound: a WAV as long as the splash and a little more, soft (never near full
    /// scale), silent at its ends.
    #[test]
    fn the_sound_is_soft() {
        let w = sound();
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(&w[8..12], b"WAVE");
        let samples: Vec<i16> = w[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c))
            .collect();
        let seconds = samples.len() as f32 / 44_100.0;
        assert!(
            seconds > TEXT_START && seconds < LENGTH + 1.0,
            "{seconds} s"
        );
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(peak > 1000 && peak < i16::MAX as u16 / 2, "soft: {peak}");
        assert_eq!(samples.first(), Some(&0));
        assert!(samples.last().is_some_and(|s| s.unsigned_abs() < 50));
    }
}
