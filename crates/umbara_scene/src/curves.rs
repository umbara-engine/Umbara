//! Curves and gradients: a number or a colour that changes along a span (a lifetime, a
//! line's length, a jump's height over its time), set by keys in the inspector.

use bevy_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::components::Color;
pub use crate::particles::{CurveKey, GradientKey};

/// A number along a span: keys at times, straight between them or smooth (without going
/// past the keys' values).
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Curve {
    pub keys: Vec<CurveKey>,
    pub smooth: bool,
}

impl Curve {
    /// From `(0, a)` to `(1, b)`, straight.
    pub fn linear(a: f32, b: f32) -> Curve {
        Curve {
            keys: vec![
                CurveKey {
                    time: 0.0,
                    value: a,
                },
                CurveKey {
                    time: 1.0,
                    value: b,
                },
            ],
            smooth: false,
        }
    }

    /// The keys by time.
    pub fn sorted(&self) -> Vec<CurveKey> {
        let mut k = self.keys.clone();
        k.sort_by(|a, b| a.time.total_cmp(&b.time));
        k
    }

    /// Its keys by time: as they are when they're in order already (they almost always
    /// are; no copy each time it's evaluated).
    fn in_order(&self) -> std::borrow::Cow<'_, [CurveKey]> {
        if self
            .keys
            .is_sorted_by(|a, b| a.time.total_cmp(&b.time).is_le())
        {
            std::borrow::Cow::Borrowed(&self.keys)
        } else {
            std::borrow::Cow::Owned(self.sorted())
        }
    }

    /// Its value at `t`: the first key's before it, the last's after.
    pub fn evaluate(&self, t: f32) -> f32 {
        let k = self.in_order();
        let (Some(first), Some(last)) = (k.first(), k.last()) else {
            return 0.0;
        };
        // One key, or no time (NaN): the first key's value (between keys needs two).
        if k.len() < 2 || t.is_nan() || t <= first.time {
            return first.value;
        }
        if t >= last.time {
            return last.value;
        }
        let i = k.windows(2).position(|w| t <= w[1].time).unwrap_or(0);
        let (a, b) = (k[i], k[i + 1]);
        let h = (b.time - a.time).max(1e-6);
        let s = (t - a.time) / h;
        if !self.smooth {
            return a.value + (b.value - a.value) * s;
        }
        // Monotone cubic (Fritsch and Carlson): smooth, never past its keys.
        let slope =
            |i: usize| (k[i + 1].value - k[i].value) / (k[i + 1].time - k[i].time).max(1e-6);
        let tangent = |j: usize| -> f32 {
            if j == 0 {
                return slope(0);
            }
            if j == k.len() - 1 {
                return slope(j - 1);
            }
            let (d0, d1) = (slope(j - 1), slope(j));
            if d0 * d1 <= 0.0 {
                0.0
            } else {
                let (w0, w1) = (
                    2.0 * (k[j + 1].time - k[j].time) + (k[j].time - k[j - 1].time),
                    (k[j + 1].time - k[j].time) + 2.0 * (k[j].time - k[j - 1].time),
                );
                (w0 + w1) / (w0 / d0 + w1 / d1)
            }
        };
        let (m0, m1) = (tangent(i) * h, tangent(i + 1) * h);
        let (s2, s3) = (s * s, s * s * s);
        (2.0 * s3 - 3.0 * s2 + 1.0) * a.value
            + (s3 - 2.0 * s2 + s) * m0
            + (-2.0 * s3 + 3.0 * s2) * b.value
            + (s3 - s2) * m1
    }

    /// The lowest and highest of its keys' values (and 0 to 1 when it has none, or they're
    /// all the same), for drawing it.
    pub fn range(&self) -> (f32, f32) {
        let lo = self
            .keys
            .iter()
            .map(|k| k.value)
            .fold(f32::INFINITY, f32::min);
        let hi = self
            .keys
            .iter()
            .map(|k| k.value)
            .fold(f32::NEG_INFINITY, f32::max);
        if !lo.is_finite() || (hi - lo).abs() < 1e-6 {
            let base = if lo.is_finite() { lo } else { 0.0 };
            return (base.min(0.0), base.max(1.0));
        }
        (lo, hi)
    }
}

/// A colour and an opacity along a span, mixed between its keys.
#[derive(Clone, Debug, Default, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct Gradient {
    pub keys: Vec<GradientKey>,
}

impl Gradient {
    /// From one colour to another, opaque.
    pub fn between(a: Color, b: Color) -> Gradient {
        Gradient {
            keys: vec![
                GradientKey {
                    time: 0.0,
                    color: a,
                    opacity: 1.0,
                },
                GradientKey {
                    time: 1.0,
                    color: b,
                    opacity: 1.0,
                },
            ],
        }
    }

    /// Its colour and opacity at `t`: the first key's before it, the last's after; white
    /// when it has no keys.
    pub fn evaluate(&self, t: f32) -> (Color, f32) {
        // In order already, almost always: then not copied.
        let k: std::borrow::Cow<'_, [_]> = if self
            .keys
            .is_sorted_by(|a, b| a.time.total_cmp(&b.time).is_le())
        {
            std::borrow::Cow::Borrowed(&self.keys)
        } else {
            let mut k = self.keys.clone();
            k.sort_by(|a, b| a.time.total_cmp(&b.time));
            std::borrow::Cow::Owned(k)
        };
        let (Some(first), Some(last)) = (k.first(), k.last()) else {
            return (Color::WHITE, 1.0);
        };
        // One key, or no time (NaN): the first key's.
        if k.len() < 2 || t.is_nan() || t <= first.time {
            return (first.color, first.opacity);
        }
        if t >= last.time {
            return (last.color, last.opacity);
        }
        let i = k.windows(2).position(|w| t <= w[1].time).unwrap_or(0);
        let (a, b) = (k[i], k[i + 1]);
        let s = (t - a.time) / (b.time - a.time).max(1e-6);
        let mix = |x: f32, y: f32| x + (y - x) * s;
        (
            Color::rgb(
                mix(a.color.r, b.color.r),
                mix(a.color.g, b.color.g),
                mix(a.color.b, b.color.b),
            ),
            mix(a.opacity, b.opacity),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_go_through_their_keys() {
        let mut c = Curve::linear(0.0, 2.0);
        assert_eq!(c.evaluate(0.5), 1.0);
        assert_eq!(c.evaluate(-1.0), 0.0);
        assert_eq!(c.evaluate(3.0), 2.0);
        c.keys.push(CurveKey {
            time: 0.5,
            value: 2.0,
        });
        c.smooth = true;
        for i in 0..=100 {
            let v = c.evaluate(i as f32 / 100.0);
            assert!((0.0..=2.0 + 1e-5).contains(&v), "never past the keys: {v}");
        }
        assert!((c.evaluate(0.5) - 2.0).abs() < 1e-5);
        assert!(c.evaluate(0.25) > 1.0, "smooth rises faster than straight");
        assert_eq!(Curve::default().evaluate(0.3), 0.0);
        assert_eq!(c.range(), (0.0, 2.0));
        // No time (NaN, from a point made of a zero vector): its first key, not a panic, also
        // with one key (between keys needs two).
        assert_eq!(c.evaluate(f32::NAN), 0.0);
        c.keys.truncate(1);
        assert_eq!(c.evaluate(f32::NAN), 0.0);
        let mut g = Gradient::between(Color::rgb(1.0, 0.0, 0.0), Color::WHITE);
        g.keys.truncate(1);
        assert_eq!(g.evaluate(f32::NAN).0, Color::rgb(1.0, 0.0, 0.0));
    }

    /// Keys in any order give the same values (in order, they're read as they are; out of
    /// order, sorted first).
    #[test]
    fn curves_and_gradients_read_their_keys_in_time_order() {
        let key = |time, value| CurveKey { time, value };
        let ordered = Curve {
            keys: vec![key(0.0, 0.0), key(0.3, 2.0), key(1.0, 1.0)],
            smooth: true,
        };
        let shuffled = Curve {
            keys: vec![key(1.0, 1.0), key(0.0, 0.0), key(0.3, 2.0)],
            smooth: true,
        };
        let g = |time, r| GradientKey {
            time,
            color: Color::rgb(r, 0.0, 0.0),
            opacity: 1.0 - time,
        };
        let ordered_g = Gradient {
            keys: vec![g(0.0, 0.0), g(0.5, 1.0), g(1.0, 0.2)],
        };
        let shuffled_g = Gradient {
            keys: vec![g(0.5, 1.0), g(1.0, 0.2), g(0.0, 0.0)],
        };
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            assert_eq!(ordered.evaluate(t), shuffled.evaluate(t), "{t}");
            assert_eq!(ordered_g.evaluate(t), shuffled_g.evaluate(t), "{t}");
        }
        assert!((ordered.evaluate(0.3) - 2.0).abs() < 1e-5);
        assert!((ordered_g.evaluate(0.5).0.r - 1.0).abs() < 1e-5);
    }

    #[test]
    fn gradients_mix_their_keys() {
        let g = Gradient::between(Color::rgb(0.0, 0.0, 0.0), Color::WHITE);
        let (c, a) = g.evaluate(0.25);
        assert!((c.r - 0.25).abs() < 1e-6 && a == 1.0);
        assert_eq!(Gradient::default().evaluate(0.5), (Color::WHITE, 1.0));
    }
}
