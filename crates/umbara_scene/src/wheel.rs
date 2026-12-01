//! Wheels for vehicles: on children of a Rigid Body (the car), each a wheel that holds it up
//! on a spring and grips the ground through its tyre, driven, braked and steered by scripts.

use bevy_reflect::Reflect;
use serde::{Deserialize, Serialize};

/// A wheel of the Rigid Body above it. Its tyre (a cylinder `width` wide, or a ray when 0) is
/// swept down from where the entity is (the body's down) by up to `suspension_distance`;
/// a spring holds the body up over it. The tyre grips by how much it slips: along the way
/// it rolls (its spin against the ground's speed) and sideways (the angle it slides at),
/// most at the peak slips, less sliding past them, times the ground's friction. The wheel
/// spins of its own (its mass): torque spins it up, brakes slow it, a locked wheel slides.
/// It doesn't collide with anything itself (the body needs a collider of its own for that).
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct WheelCollider {
    pub enabled: bool,
    pub radius: f32,
    /// The tyre's width, swept as a cylinder; 0: a ray (cheaper, misses kerbs' edges).
    pub width: f32,
    /// Kilograms: how quickly torque and the ground spin it.
    pub mass: f32,
    /// How far the wheel hangs below where it is when nothing presses it (meters).
    pub suspension_distance: f32,
    /// The spring (newtons a meter pressed) and its damper (newton seconds a meter).
    pub spring: f32,
    pub damper: f32,
    /// How much it grips at the peak: times the load on it (1: as much as the load).
    pub forward_grip: f32,
    pub side_grip: f32,
    /// Where grip peaks: the share it spins faster or slower than the ground (0.1: 10 %),
    /// and the angle it slides at sideways (degrees).
    pub forward_slip_peak: f32,
    pub side_slip_peak: f32,
    /// The grip left sliding well past the peak (a share of the peak's).
    pub slide_grip: f32,
    /// What rolling costs: a share of the load.
    pub rolling_resistance: f32,
    /// How grip is worked out: a simple curve (easy to tune), or Pacejka's Magic Formula
    /// with load sensitivity and a lag before sideways grip builds (simulators).
    pub tyre_model: TyreModel,
    /// Magic Formula: along the way it rolls (by the slip ratio: 0.1 spins 10 % faster than
    /// the ground) and sideways (by the slip angle, in radians).
    pub longitudinal: MagicFormula,
    pub lateral: MagicFormula,
    /// Magic Formula: how much less a tyre grips, for its load, as the load grows past
    /// `nominal_load` (newtons): 0.1 is 10 % less at twice the load. Heavier corners of a
    /// car grip less than their share: what makes weight transfer matter.
    pub load_sensitivity: f32,
    pub nominal_load: f32,
    /// Magic Formula: meters the tyre rolls before its sideways grip builds (0: at once).
    /// Steadier at low speed, and the delay real tyres have.
    pub relaxation_length: f32,
    /// What scripts drive it with: its engine's torque (newton meters, positive forward),
    /// its brake's (it also holds the car still on a slope), and where it points (degrees,
    /// positive to the right).
    pub motor_torque: f32,
    pub brake_torque: f32,
    pub steer_angle: f32,
}

impl Default for WheelCollider {
    fn default() -> Self {
        WheelCollider {
            enabled: true,
            radius: 0.35,
            width: 0.25,
            mass: 20.0,
            suspension_distance: 0.3,
            spring: 35_000.0,
            damper: 4_500.0,
            forward_grip: 1.0,
            side_grip: 1.0,
            forward_slip_peak: 0.1,
            side_slip_peak: 8.0,
            slide_grip: 0.75,
            rolling_resistance: 0.015,
            tyre_model: TyreModel::Simple,
            longitudinal: MagicFormula {
                stiffness: 10.0,
                shape: 1.65,
                peak: 1.0,
                curvature: 0.5,
            },
            lateral: MagicFormula {
                stiffness: 10.0,
                shape: 1.3,
                peak: 1.0,
                curvature: 0.5,
            },
            load_sensitivity: 0.1,
            nominal_load: 4000.0,
            relaxation_length: 0.3,
            motor_torque: 0.0,
            brake_torque: 0.0,
            steer_angle: 0.0,
        }
    }
}

/// How a tyre's grip is worked out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect, Serialize, Deserialize)]
pub enum TyreModel {
    /// Grip rising to its peak at the slip set, falling to `slide_grip` sliding: easy to
    /// tune (most games).
    #[default]
    Simple,
    /// Pacejka's Magic Formula (racing and driving simulators).
    MagicFormula,
}

/// One direction of Pacejka's Magic Formula: the grip, as a share of the load, at slip `x`:
/// `peak · sin(shape · atan(stiffness · x − curvature · (stiffness · x − atan(stiffness · x))))`.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct MagicFormula {
    /// B: how steeply grip rises from no slip.
    pub stiffness: f32,
    /// C: the curve's shape (about 1.3 sideways, 1.65 along).
    pub shape: f32,
    /// D: the most it grips (times the load).
    pub peak: f32,
    /// E: how the grip falls away past the peak (closer to 1: more gently; below 0: more
    /// sharply).
    pub curvature: f32,
}

impl Default for MagicFormula {
    fn default() -> Self {
        MagicFormula {
            stiffness: 10.0,
            shape: 1.5,
            peak: 1.0,
            curvature: 0.5,
        }
    }
}

impl MagicFormula {
    /// The grip at slip `x`, as a share of the load (signed as `x`).
    pub fn grip(&self, x: f32) -> f32 {
        let bx = self.stiffness * x;
        self.peak * (self.shape * (bx - self.curvature * (bx - bx.atan())).atan()).sin()
    }
}

/// How much a tyre's grip, for its load, falls as the load grows past `nominal` (Magic
/// Formula wheels): 1 at it.
pub fn load_factor(c: &WheelCollider, load: f32) -> f32 {
    if c.tyre_model != TyreModel::MagicFormula {
        return 1.0;
    }
    (1.0 - c.load_sensitivity * (load / c.nominal_load.max(1.0) - 1.0)).clamp(0.2, 2.0)
}

/// A bar between two wheels of a body (`left` and `right`, their entities) that resists the
/// body leaning: one pressed more than the other presses the other down too, by
/// `stiffness` newtons a meter of difference. Put it on the body.
#[derive(Clone, Copy, Debug, PartialEq, Reflect, Serialize, Deserialize)]
#[serde(default)]
pub struct AntiRollBar {
    pub enabled: bool,
    pub left: crate::components::EntityId,
    pub right: crate::components::EntityId,
    pub stiffness: f32,
}

impl Default for AntiRollBar {
    fn default() -> Self {
        AntiRollBar {
            enabled: true,
            left: crate::components::EntityId(0),
            right: crate::components::EntityId(0),
            stiffness: 15_000.0,
        }
    }
}

/// How much a tyre grips at slip `x`, peaking at `peak` (a share of its peak grip, signed
/// as `x`): rising to 1 at the peak, falling to `slide` well past it (three times it).
pub fn slip_curve(x: f32, peak: f32, slide: f32) -> f32 {
    let t = x.abs() / peak.max(1e-4);
    let g = if t <= 1.0 {
        (t * std::f32::consts::FRAC_PI_2).sin()
    } else {
        let s = ((t - 1.0) / 2.0).clamp(0.0, 1.0);
        1.0 - (1.0 - slide.clamp(0.0, 1.0)) * s * s * (3.0 - 2.0 * s)
    };
    g.copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Magic Formula: nothing without slip, a peak near its D, less sliding past it; the
    /// load sensitivity takes grip from heavier tyres.
    #[test]
    fn the_magic_formula_peaks_and_falls_away() {
        let c = WheelCollider::default();
        let f = c.longitudinal;
        assert_eq!(f.grip(0.0), 0.0);
        let best = (1..100)
            .map(|i| f.grip(i as f32 * 0.005))
            .fold(0.0f32, f32::max);
        assert!((best - f.peak).abs() < 0.01, "{best}");
        assert!(f.grip(1.0) < best * 0.95, "sliding");
        assert!(f.grip(-0.1) < 0.0, "signed");
        let mf = WheelCollider {
            tyre_model: TyreModel::MagicFormula,
            ..c
        };
        assert_eq!(load_factor(&c, 8000.0), 1.0, "simple tyres: none");
        assert!((load_factor(&mf, mf.nominal_load) - 1.0).abs() < 1e-6);
        assert!((load_factor(&mf, mf.nominal_load * 2.0) - 0.9).abs() < 1e-5);
    }

    #[test]
    fn tyres_grip_most_at_their_peak_and_less_sliding() {
        assert_eq!(slip_curve(0.0, 0.1, 0.75), 0.0);
        assert!((slip_curve(0.1, 0.1, 0.75) - 1.0).abs() < 1e-6);
        assert!((slip_curve(-0.1, 0.1, 0.75) + 1.0).abs() < 1e-6);
        assert!(slip_curve(0.05, 0.1, 0.75) > 0.6);
        assert!((slip_curve(0.5, 0.1, 0.75) - 0.75).abs() < 1e-6);
        let mut last = 0.0;
        for i in 0..=10 {
            let g = slip_curve(i as f32 * 0.01, 0.1, 0.75);
            assert!(g >= last);
            last = g;
        }
    }
}
