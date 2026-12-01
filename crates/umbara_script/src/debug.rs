//! `Debug`: lines scripts draw to see what they compute (rays, ranges, paths). The editor
//! draws them over its Scene and Game views while playing; built games don't.

use std::cell::RefCell;
use std::rc::Rc;

use glam::{Quat, Vec3};
use mlua::{Lua, Table, Value};

use crate::quat::LuaQuat;
use crate::{from_euler_degrees, vec3};

/// A line to draw, in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebugLine {
    pub from: Vec3,
    pub to: Vec3,
    pub color: Vec3,
}

/// The lines drawn and how long each lasts.
#[derive(Default)]
pub(crate) struct DebugLines {
    lines: Vec<(DebugLine, Until)>,
}

#[derive(Clone, Copy)]
enum Until {
    /// The frame it was drawn in, and no longer.
    Frame(u64),
    /// Until then (unscaled game time).
    Time(f64),
}

/// More would only slow the editor down: a script drawing every frame without end.
const MAX_LINES: usize = 200_000;

impl DebugLines {
    /// At a frame's start: those whose time is up go.
    pub fn expire(&mut self, frame: u64, unscaled_time: f64) {
        self.lines.retain(|(_, u)| match *u {
            Until::Frame(f) => f >= frame,
            Until::Time(t) => t > unscaled_time,
        });
    }

    pub fn current(&self) -> Vec<DebugLine> {
        self.lines.iter().map(|(l, _)| *l).collect()
    }

    fn push(&mut self, line: DebugLine, until: Until) {
        if self.lines.len() < MAX_LINES {
            self.lines.push((line, until));
        }
    }
}

pub(crate) type Shared = Rc<RefCell<DebugLines>>;

/// A circle of `n` segments about `c` in the plane of `u` and `v` (unit, at right angles).
fn circle(c: Vec3, u: Vec3, v: Vec3, r: f32, n: usize) -> Vec<(Vec3, Vec3)> {
    let at = |i: usize| {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        c + (u * a.cos() + v * a.sin()) * r
    };
    (0..n).map(|i| (at(i), at(i + 1))).collect()
}

/// The segments of a shape: "line" (`a` to `b`), "ray" (from `a` along `b`), "sphere"
/// (centre `a`, radius `b`), "box" (centre `a`, size `b`, turned by `rot`), "capsule" (the
/// centres of its ends `a` and `b`, radius `r`).
pub(crate) fn segments(
    kind: &str,
    a: Vec3,
    b: Value,
    r: f32,
    rot: Quat,
) -> mlua::Result<Vec<(Vec3, Vec3)>> {
    let need = |v: &Value| {
        vec3(v).ok_or_else(|| mlua::Error::runtime(format!("Debug.draw_{kind} needs vectors")))
    };
    Ok(match kind {
        "line" => vec![(a, need(&b)?)],
        "ray" => vec![(a, a + need(&b)?)],
        "sphere" => {
            let r = match b {
                Value::Number(n) => n as f32,
                Value::Integer(n) => n as f32,
                _ => return Err(mlua::Error::runtime("Debug.draw_sphere needs a radius")),
            };
            let mut out = circle(a, Vec3::X, Vec3::Y, r, 32);
            out.extend(circle(a, Vec3::X, Vec3::Z, r, 32));
            out.extend(circle(a, Vec3::Y, Vec3::Z, r, 32));
            out
        }
        "box" => {
            let h = need(&b)?.abs() * 0.5;
            let corner = |i: usize| {
                a + rot
                    * Vec3::new(
                        if i & 1 == 0 { -h.x } else { h.x },
                        if i & 2 == 0 { -h.y } else { h.y },
                        if i & 4 == 0 { -h.z } else { h.z },
                    )
            };
            let mut out = Vec::new();
            for i in 0..8 {
                for bit in [1, 2, 4] {
                    if i & bit == 0 {
                        out.push((corner(i), corner(i | bit)));
                    }
                }
            }
            out
        }
        _ => {
            let b = need(&b)?;
            let axis = (b - a).normalize_or(Vec3::Y);
            let u = axis.any_orthonormal_vector();
            let v = axis.cross(u);
            let mut out = Vec::new();
            for end in [a, b] {
                out.extend(circle(end, u, v, r, 24));
            }
            for side in [u, v, -u, -v] {
                out.push((a + side * r, b + side * r));
            }
            // The rounded ends: half circles beyond each end.
            for (end, dir) in [(a, -axis), (b, axis)] {
                for side in [u, v] {
                    let half: Vec<(Vec3, Vec3)> =
                        circle(end, side, dir, r, 24).into_iter().take(12).collect();
                    out.extend(half);
                }
            }
            out
        }
    })
}

/// What `Debug` draws: the shape, where, its size, its radius, its rotation, its colour, for
/// how long.
type DrawArgs = (
    String,
    Value,
    Value,
    Option<f32>,
    Option<Value>,
    Option<Value>,
    Option<f64>,
);

/// `Debug`'s engine function: `engine.debug_draw(kind, a, b, radius, rotation, color,
/// duration)`.
pub(crate) fn register(lua: &Lua, engine: &Table, lines: Shared) -> mlua::Result<()> {
    let e = engine.clone();
    engine.set(
        "debug_draw",
        lua.create_function(move |_, (kind, a, b, r, rot, color, duration): DrawArgs| {
            let a = vec3(&a).ok_or_else(|| {
                mlua::Error::runtime(format!("Debug.draw_{kind} needs a position (a vector)"))
            })?;
            let rot = match &rot {
                Some(Value::UserData(u)) => u.borrow::<LuaQuat>()?.0,
                Some(v) => vec3(v).map_or(Quat::IDENTITY, from_euler_degrees),
                None => Quat::IDENTITY,
            };
            let color = color.as_ref().and_then(vec3).unwrap_or(Vec3::ONE);
            let until = match duration {
                Some(d) if d > 0.0 => {
                    Until::Time(e.raw_get::<f64>("unscaled_time").unwrap_or(0.0) + d)
                }
                _ => Until::Frame(e.raw_get::<f64>("frame").unwrap_or(0.0) as u64),
            };
            let mut l = lines.borrow_mut();
            for (from, to) in segments(&kind, a, b, r.unwrap_or(0.5), rot)? {
                l.push(DebugLine { from, to, color }, until);
            }
            Ok(())
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_become_their_edges() {
        let b = segments(
            "box",
            Vec3::ZERO,
            Value::Vector(mlua::Vector::new(2.0, 2.0, 2.0)),
            0.0,
            Quat::IDENTITY,
        );
        let Ok(b) = b else {
            unreachable!("a box");
        };
        assert_eq!(b.len(), 12);
        assert!(
            b.iter()
                .all(|(p, q)| (*p - *q).length() == 2.0 && p.abs().max_element() == 1.0)
        );
        let Ok(s) = segments(
            "sphere",
            Vec3::ZERO,
            Value::Number(3.0),
            0.0,
            Quat::IDENTITY,
        ) else {
            unreachable!("a sphere");
        };
        assert!(s.iter().all(|(p, _)| (p.length() - 3.0).abs() < 1e-4));
        let mut lines = DebugLines::default();
        let line = DebugLine {
            from: Vec3::ZERO,
            to: Vec3::X,
            color: Vec3::ONE,
        };
        lines.push(line, Until::Frame(5));
        lines.push(line, Until::Time(2.0));
        lines.expire(5, 1.0);
        assert_eq!(
            lines.current().len(),
            2,
            "both for the frame they were drawn in"
        );
        lines.expire(6, 1.5);
        assert_eq!(lines.current().len(), 1);
        lines.expire(7, 2.0);
        assert!(lines.current().is_empty());
    }
}
