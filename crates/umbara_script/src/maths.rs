//! `Maths`, `Random`, `Plane` and `Bounds`: the maths games keep rewriting, done once.
//!
//! `Maths`' functions take numbers or vectors where both make sense (`move_towards`,
//! `smooth_damp`). Angles are degrees. Everything goes through Rust's libm, so it gives the
//! same results on every platform (see `portable_math`).

use std::cell::RefCell;
use std::rc::Rc;

use glam::{Quat, Vec3};
use mlua::{FromLua, Lua, MetaMethod, Table, UserData, UserDataFields, UserDataMethods, Value};

use crate::quat::LuaQuat;
use crate::{to_lua_vec, vec3};

fn err(text: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(text.into())
}

fn need_vec(v: &Value, what: &str) -> mlua::Result<Vec3> {
    vec3(v).ok_or_else(|| err(format!("{what} needs a vector (vector.create(x, y, z))")))
}

fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

/// A number or a vector, for the functions that take either.
#[derive(Clone, Copy)]
enum Num {
    S(f64),
    V(Vec3),
}

impl Num {
    fn of(v: &Value, what: &str) -> mlua::Result<Num> {
        if let Some(n) = number(v) {
            return Ok(Num::S(n));
        }
        vec3(v)
            .map(Num::V)
            .ok_or_else(|| err(format!("{what} takes numbers or vectors")))
    }

    fn into_lua(self) -> Value {
        match self {
            Num::S(n) => Value::Number(n),
            Num::V(v) => to_lua_vec(v),
        }
    }
}

/// `a` moved towards `b` by at most `d`.
pub fn move_towards(a: f64, b: f64, d: f64) -> f64 {
    if (b - a).abs() <= d {
        b
    } else {
        a + (b - a).signum() * d
    }
}

/// The shortest turn from `a` to `b`, degrees (-180 to 180).
pub fn delta_angle(a: f64, b: f64) -> f64 {
    let d = wrap(b - a, 360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// `t` wrapped into 0 to `length`.
pub fn wrap(t: f64, length: f64) -> f64 {
    if length == 0.0 {
        return 0.0;
    }
    (t - (t / length).floor() * length).clamp(0.0, length)
}

/// `t` going back and forth between 0 and `length`.
pub fn ping_pong(t: f64, length: f64) -> f64 {
    let t = wrap(t, length * 2.0);
    length - (t - length).abs()
}

pub fn inverse_lerp(a: f64, b: f64, v: f64) -> f64 {
    if a == b {
        0.0
    } else {
        ((v - a) / (b - a)).clamp(0.0, 1.0)
    }
}

/// From `a` to `b` as `t` goes 0 to 1, easing in and out.
pub fn smooth_step(a: f64, b: f64, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let t = t * t * (3.0 - 2.0 * t);
    a + (b - a) * t
}

/// One step of a critically damped spring from `x` (moving at `v`) to `target`, reaching it
/// in about `smooth_time` seconds, never faster than `max_speed`: the new value and velocity.
pub fn smooth_damp(
    x: f64,
    target: f64,
    v: f64,
    smooth_time: f64,
    max_speed: f64,
    dt: f64,
) -> (f64, f64) {
    let smooth_time = smooth_time.max(0.0001);
    let omega = 2.0 / smooth_time;
    let k = omega * dt;
    let exp = 1.0 / (1.0 + k + 0.48 * k * k + 0.235 * k * k * k);
    let max_change = max_speed * smooth_time;
    let change = (x - target).clamp(-max_change, max_change);
    let to = x - change;
    let temp = (v + omega * change) * dt;
    let mut v2 = (v - omega * temp) * exp;
    let mut out = to + (change + temp) * exp;
    // Never past the target.
    if (target - x > 0.0) == (out > target) {
        out = target;
        v2 = if dt > 0.0 { (out - target) / dt } else { 0.0 };
    }
    (out, v2)
}

/// The vector version: the same spring, along the line to the target.
fn smooth_damp_vec(
    x: Vec3,
    target: Vec3,
    v: Vec3,
    smooth_time: f64,
    max_speed: f64,
    dt: f64,
) -> (Vec3, Vec3) {
    let smooth_time = smooth_time.max(0.0001) as f32;
    let dt = dt as f32;
    let omega = 2.0 / smooth_time;
    let k = omega * dt;
    let exp = 1.0 / (1.0 + k + 0.48 * k * k + 0.235 * k * k * k);
    let max_change = max_speed as f32 * smooth_time;
    let change = (x - target).clamp_length_max(max_change);
    let to = x - change;
    let temp = (v + omega * change) * dt;
    let mut v2 = (v - omega * temp) * exp;
    let mut out = to + (change + temp) * exp;
    if (target - x).dot(out - target) > 0.0 {
        out = target;
        v2 = if dt > 0.0 {
            (out - target) / dt
        } else {
            Vec3::ZERO
        };
    }
    (out, v2)
}

fn signed_angle(a: Vec3, b: Vec3, axis: Vec3) -> f64 {
    let angle = unsigned_angle(a, b);
    let s = axis.dot(a.cross(b));
    if s < 0.0 { -angle } else { angle }
}

fn unsigned_angle(a: Vec3, b: Vec3) -> f64 {
    let (a, b) = (a.as_dvec3(), b.as_dvec3());
    let c = a.cross(b).length();
    libm::atan2(c, a.dot(b)).to_degrees()
}

/// `h`, `s` and `v` (0 to 1) as red, green and blue.
pub fn hsv_to_rgb(h: f64, s: f64, v: f64) -> Vec3 {
    let h = wrap(h, 1.0) * 6.0;
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let (r, g, b) = match i as i32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    Vec3::new(r as f32, g as f32, b as f32)
}

pub fn rgb_to_hsv(c: Vec3) -> (f64, f64, f64) {
    let (r, g, b) = (f64::from(c.x), f64::from(c.y), f64::from(c.z));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        wrap((g - b) / d, 6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

/// "#rrggbb", "rrggbb" or "#rgb" as a colour.
pub fn parse_hex(text: &str) -> Option<Vec3> {
    let t = text.trim().trim_start_matches('#');
    let digits: Vec<u32> = t.chars().map(|c| c.to_digit(16)).collect::<Option<_>>()?;
    let c = match digits.as_slice() {
        [r, g, b] => [r * 17, g * 17, b * 17],
        [r1, r2, g1, g2, b1, b2] | [r1, r2, g1, g2, b1, b2, _, _] => {
            [r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2]
        }
        _ => return None,
    };
    Some(Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 255.0)
}

fn dt_of(engine: &Table, given: Option<f64>) -> f64 {
    given.unwrap_or_else(|| engine.raw_get::<f64>("dt").unwrap_or(0.0))
}

/// The `Maths` table.
pub fn library(lua: &Lua, engine: Table) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set(
        "move_towards",
        lua.create_function(|_, (a, b, d): (Value, Value, f64)| {
            Ok(match (
                Num::of(&a, "Maths.move_towards")?,
                Num::of(&b, "Maths.move_towards")?,
            ) {
                (Num::S(a), Num::S(b)) => Num::S(move_towards(a, b, d)),
                (Num::V(a), Num::V(b)) => {
                    let to = b - a;
                    let len = to.length();
                    Num::V(if len <= d as f32 || len == 0.0 {
                        b
                    } else {
                        a + to / len * d as f32
                    })
                }
                _ => return Err(err("Maths.move_towards: both numbers, or both vectors")),
            }
            .into_lua())
        })?,
    )?;
    t.set(
        "move_towards_angle",
        lua.create_function(|_, (a, b, d): (f64, f64, f64)| {
            let delta = delta_angle(a, b);
            if -d < delta && delta < d {
                Ok(b)
            } else {
                Ok(move_towards(a, a + delta, d))
            }
        })?,
    )?;
    t.set(
        "lerp_angle",
        lua.create_function(|_, (a, b, k): (f64, f64, f64)| {
            Ok(a + delta_angle(a, b) * k.clamp(0.0, 1.0))
        })?,
    )?;
    t.set(
        "delta_angle",
        lua.create_function(|_, (a, b): (f64, f64)| Ok(delta_angle(a, b)))?,
    )?;
    t.set(
        "inverse_lerp",
        lua.create_function(|_, (a, b, v): (f64, f64, f64)| Ok(inverse_lerp(a, b, v)))?,
    )?;
    t.set(
        "ping_pong",
        lua.create_function(|_, (x, len): (f64, f64)| Ok(ping_pong(x, len)))?,
    )?;
    t.set(
        "wrap",
        lua.create_function(|_, (x, len): (f64, f64)| Ok(wrap(x, len)))?,
    )?;
    t.set(
        "smooth_step",
        lua.create_function(|_, (a, b, k): (f64, f64, f64)| Ok(smooth_step(a, b, k)))?,
    )?;
    t.set(
        "approximately",
        lua.create_function(|_, (a, b, eps): (f64, f64, Option<f64>)| {
            let eps = eps.unwrap_or_else(|| (1e-6 * a.abs().max(b.abs())).max(1e-6));
            Ok((a - b).abs() <= eps)
        })?,
    )?;
    let e = engine.clone();
    t.set(
        "smooth_damp",
        lua.create_function(
            move |_,
                  (x, target, v, time, max, dt): (
                Value,
                Value,
                Value,
                f64,
                Option<f64>,
                Option<f64>,
            )| {
                let dt = dt_of(&e, dt);
                let max = max.unwrap_or(f64::INFINITY);
                let what = "Maths.smooth_damp";
                Ok(
                    match (
                        Num::of(&x, what)?,
                        Num::of(&target, what)?,
                        Num::of(&v, what)?,
                    ) {
                        (Num::S(x), Num::S(t), Num::S(v)) => {
                            let (a, b) = smooth_damp(x, t, v, time, max, dt);
                            (Value::Number(a), Value::Number(b))
                        }
                        (Num::V(x), Num::V(t), Num::V(v)) => {
                            let (a, b) = smooth_damp_vec(x, t, v, time, max, dt);
                            (to_lua_vec(a), to_lua_vec(b))
                        }
                        _ => return Err(err("Maths.smooth_damp: all numbers, or all vectors")),
                    },
                )
            },
        )?,
    )?;
    let e = engine;
    t.set(
        "smooth_damp_angle",
        lua.create_function(
            move |_,
                  (x, target, v, time, max, dt): (
                f64,
                f64,
                f64,
                f64,
                Option<f64>,
                Option<f64>,
            )| {
                let dt = dt_of(&e, dt);
                let target = x + delta_angle(x, target);
                Ok(smooth_damp(x, target, v, time, max.unwrap_or(f64::INFINITY), dt))
            },
        )?,
    )?;
    // Vectors.
    t.set(
        "project",
        lua.create_function(|_, (v, on): (Value, Value)| {
            let (v, on) = (
                need_vec(&v, "Maths.project")?,
                need_vec(&on, "Maths.project")?,
            );
            let l = on.length_squared();
            Ok(to_lua_vec(if l < 1e-12 {
                Vec3::ZERO
            } else {
                on * (v.dot(on) / l)
            }))
        })?,
    )?;
    t.set(
        "project_on_plane",
        lua.create_function(|_, (v, n): (Value, Value)| {
            let what = "Maths.project_on_plane";
            let (v, n) = (need_vec(&v, what)?, need_vec(&n, what)?);
            let l = n.length_squared();
            Ok(to_lua_vec(if l < 1e-12 {
                v
            } else {
                v - n * (v.dot(n) / l)
            }))
        })?,
    )?;
    t.set(
        "reflect",
        lua.create_function(|_, (v, n): (Value, Value)| {
            let (v, n) = (
                need_vec(&v, "Maths.reflect")?,
                need_vec(&n, "Maths.reflect")?,
            );
            let n = n.normalize_or_zero();
            Ok(to_lua_vec(v - 2.0 * v.dot(n) * n))
        })?,
    )?;
    t.set(
        "angle",
        lua.create_function(|_, (a, b): (Value, Value)| {
            Ok(unsigned_angle(
                need_vec(&a, "Maths.angle")?,
                need_vec(&b, "Maths.angle")?,
            ))
        })?,
    )?;
    t.set(
        "signed_angle",
        lua.create_function(|_, (a, b, axis): (Value, Value, Value)| {
            let what = "Maths.signed_angle";
            Ok(signed_angle(
                need_vec(&a, what)?,
                need_vec(&b, what)?,
                need_vec(&axis, what)?,
            ))
        })?,
    )?;
    t.set(
        "clamp_magnitude",
        lua.create_function(|_, (v, max): (Value, f64)| {
            Ok(to_lua_vec(
                need_vec(&v, "Maths.clamp_magnitude")?.clamp_length_max(max.max(0.0) as f32),
            ))
        })?,
    )?;
    t.set(
        "distance",
        lua.create_function(|_, (a, b): (Value, Value)| {
            Ok(need_vec(&a, "Maths.distance")?.distance(need_vec(&b, "Maths.distance")?))
        })?,
    )?;
    // Turned from `a` towards `b` (directions, keeping their length), by `t` of the way.
    t.set(
        "slerp",
        lua.create_function(|_, (a, b, k): (Value, Value, f64)| {
            let (a, b) = (need_vec(&a, "Maths.slerp")?, need_vec(&b, "Maths.slerp")?);
            let k = k.clamp(0.0, 1.0) as f32;
            let (la, lb) = (a.length(), b.length());
            if la < 1e-9 || lb < 1e-9 {
                return Ok(to_lua_vec(a.lerp(b, k)));
            }
            let q = Quat::from_rotation_arc(a / la, b / lb);
            let dir = Quat::IDENTITY.slerp(q, k) * (a / la);
            Ok(to_lua_vec(dir * (la + (lb - la) * k)))
        })?,
    )?;
    // Colours.
    t.set(
        "hsv",
        lua.create_function(|_, (h, s, v): (f64, f64, f64)| Ok(to_lua_vec(hsv_to_rgb(h, s, v))))?,
    )?;
    t.set(
        "to_hsv",
        lua.create_function(|_, c: Value| Ok(rgb_to_hsv(need_vec(&c, "Maths.to_hsv")?)))?,
    )?;
    t.set(
        "hex",
        lua.create_function(|_, text: String| {
            parse_hex(&text)
                .map(to_lua_vec)
                .ok_or_else(|| err(format!("Maths.hex: \"{text}\" isn't a colour like #ff8800")))
        })?,
    )?;
    t.set(
        "to_hex",
        lua.create_function(|_, c: Value| {
            let c = need_vec(&c, "Maths.to_hex")?.clamp(Vec3::ZERO, Vec3::ONE) * 255.0;
            let c = c.round();
            Ok(format!(
                "#{:02x}{:02x}{:02x}",
                c.x as u8, c.y as u8, c.z as u8
            ))
        })?,
    )?;
    Ok(t)
}

/// A small, fast generator (xoshiro128++), the same on every platform.
#[derive(Clone, Debug)]
pub struct Rng([u32; 4]);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        // splitmix64 spreads the seed over the state.
        let mut z = seed;
        let mut next = || {
            z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        };
        let (a, b) = (next(), next());
        Rng([a as u32, (a >> 32) as u32, b as u32, (b >> 32) as u32 | 1])
    }

    pub fn next_u32(&mut self) -> u32 {
        let s = &mut self.0;
        let result = s[0].wrapping_add(s[3]).rotate_left(7).wrapping_add(s[0]);
        let t = s[1] << 9;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(11);
        result
    }

    /// 0 to 1, 1 excluded.
    pub fn value(&mut self) -> f64 {
        let hi = u64::from(self.next_u32() >> 5);
        let lo = u64::from(self.next_u32() >> 6);
        ((hi << 26) | lo) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.value()
    }

    /// A whole number from `a` to `b`, both included.
    pub fn integer(&mut self, a: i64, b: i64) -> i64 {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        let span = (hi - lo) as u64 + 1;
        lo + ((self.value() * span as f64) as u64).min(span - 1) as i64
    }

    pub fn on_unit_sphere(&mut self) -> Vec3 {
        let z = self.range(-1.0, 1.0);
        let a = self.range(0.0, std::f64::consts::TAU);
        let r = (1.0 - z * z).max(0.0).sqrt();
        Vec3::new(
            (r * libm::cos(a)) as f32,
            (r * libm::sin(a)) as f32,
            z as f32,
        )
    }

    pub fn inside_unit_sphere(&mut self) -> Vec3 {
        let r = libm::cbrt(self.value());
        self.on_unit_sphere() * r as f32
    }

    pub fn inside_unit_circle(&mut self) -> Vec3 {
        let r = self.value().sqrt();
        let a = self.range(0.0, std::f64::consts::TAU);
        Vec3::new((r * libm::cos(a)) as f32, (r * libm::sin(a)) as f32, 0.0)
    }

    pub fn rotation(&mut self) -> Quat {
        // Shoemake's uniform rotations.
        let (u1, u2, u3) = (self.value(), self.value(), self.value());
        let tau = std::f64::consts::TAU;
        let (a, b) = ((1.0 - u1).sqrt(), u1.sqrt());
        Quat::from_xyzw(
            (a * libm::sin(tau * u2)) as f32,
            (a * libm::cos(tau * u2)) as f32,
            (b * libm::sin(tau * u3)) as f32,
            (b * libm::cos(tau * u3)) as f32,
        )
        .normalize()
    }
}

type Shared = Rc<RefCell<Rng>>;

/// A generator's functions, called with a dot (`Random.value()`, `rng.range(1, 6)`).
fn generator(lua: &Lua, rng: Shared) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    macro_rules! f {
        ($name:literal, |$r:ident, $args:pat_param, $ty:ty| $body:expr) => {{
            let rng = rng.clone();
            t.set(
                $name,
                lua.create_function(move |_, $args: $ty| {
                    let $r = &mut *rng.borrow_mut();
                    $body
                })?,
            )?;
        }};
    }
    f!("value", |r, (), ()| Ok(r.value()));
    f!("range", |r, (a, b), (f64, f64)| Ok(r.range(a, b)));
    f!("integer", |r, (a, b), (i64, i64)| Ok(r.integer(a, b)));
    f!("chance", |r, p, f64| Ok(r.value() < p));
    f!("on_unit_sphere", |r, (), ()| Ok(to_lua_vec(
        r.on_unit_sphere()
    )));
    f!("inside_unit_sphere", |r, (), ()| Ok(to_lua_vec(
        r.inside_unit_sphere()
    )));
    f!("inside_unit_circle", |r, (), ()| Ok(to_lua_vec(
        r.inside_unit_circle()
    )));
    f!("rotation", |r, (), ()| Ok(LuaQuat(r.rotation())));
    f!("color", |r, (), ()| Ok(to_lua_vec(Vec3::new(
        r.value() as f32,
        r.value() as f32,
        r.value() as f32
    ))));
    f!("seed", |r, seed, f64| {
        *r = Rng::new(seed.to_bits());
        Ok(())
    });
    f!("pick", |r, list, Table| {
        let n = list.raw_len();
        if n == 0 {
            return Ok(Value::Nil);
        }
        list.raw_get::<Value>(r.integer(1, n as i64))
    });
    f!("shuffle", |r, list, Table| {
        let n = list.raw_len() as i64;
        for i in (2..=n).rev() {
            let j = r.integer(1, i);
            let (a, b) = (list.raw_get::<Value>(i)?, list.raw_get::<Value>(j)?);
            list.raw_set(i, b)?;
            list.raw_set(j, a)?;
        }
        Ok(list)
    });
    Ok(t)
}

/// The `Random` table: the game's generator, and `Random.new(seed)` for others.
pub fn random_library(lua: &Lua, seed: u64) -> mlua::Result<Table> {
    let t = generator(lua, Rc::new(RefCell::new(Rng::new(seed))))?;
    t.set(
        "new",
        lua.create_function(|lua, seed: Option<f64>| {
            let seed = seed.map(f64::to_bits).unwrap_or_else(clock_seed);
            generator(lua, Rc::new(RefCell::new(Rng::new(seed))))
        })?,
    )?;
    Ok(t)
}

/// A seed from the clock, for generators nobody seeded.
pub fn clock_seed() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5eed)
}

/// A flat surface without end: its normal and its distance from the origin along it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub normal: Vec3,
    pub distance: f32,
}

impl Plane {
    pub fn new(normal: Vec3, point: Vec3) -> Plane {
        let normal = normal.normalize_or(Vec3::Y);
        Plane {
            normal,
            distance: -normal.dot(point),
        }
    }

    /// Positive on the side its normal points to.
    pub fn signed_distance(&self, p: Vec3) -> f32 {
        self.normal.dot(p) + self.distance
    }

    /// How far along the ray it is met; `None` if never (parallel, or behind).
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        let dir = dir.normalize_or_zero();
        let d = dir.dot(self.normal);
        if d.abs() < 1e-7 {
            return None;
        }
        let t = -self.signed_distance(origin) / d;
        (t >= 0.0).then_some(t)
    }
}

impl FromLua for Plane {
    fn from_lua(value: Value, _: &Lua) -> mlua::Result<Self> {
        match value {
            Value::UserData(u) => u.borrow::<Plane>().map(|p| *p),
            other => Err(err(format!(
                "a Plane was expected, not a {}",
                other.type_name()
            ))),
        }
    }
}

impl UserData for Plane {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("normal", |_, p| Ok(to_lua_vec(p.normal)));
        fields.add_field_method_get("distance", |_, p| Ok(p.distance));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("distance_to", |_, p, v: Value| {
            Ok(p.signed_distance(need_vec(&v, "Plane:distance_to")?))
        });
        methods.add_method("closest_point", |_, p, v: Value| {
            let v = need_vec(&v, "Plane:closest_point")?;
            Ok(to_lua_vec(v - p.normal * p.signed_distance(v)))
        });
        methods.add_method("side", |_, p, v: Value| {
            Ok(p.signed_distance(need_vec(&v, "Plane:side")?) > 0.0)
        });
        methods.add_method("raycast", |_, p, (o, d): (Value, Value)| {
            Ok(p.raycast(
                need_vec(&o, "Plane:raycast")?,
                need_vec(&d, "Plane:raycast")?,
            ))
        });
        methods.add_method("flipped", |_, p, ()| {
            Ok(Plane {
                normal: -p.normal,
                distance: -p.distance,
            })
        });
        methods.add_meta_method(MetaMethod::ToString, |_, p, ()| {
            Ok(format!(
                "Plane(normal ({}, {}, {}), distance {})",
                p.normal.x, p.normal.y, p.normal.z, p.distance
            ))
        });
    }
}

pub fn plane_library(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set(
        "new",
        lua.create_function(|_, (n, p): (Value, Option<Value>)| {
            let n = need_vec(&n, "Plane.new")?;
            let p = p.as_ref().and_then(vec3).unwrap_or(Vec3::ZERO);
            Ok(Plane::new(n, p))
        })?,
    )?;
    t.set(
        "from_points",
        lua.create_function(|_, (a, b, c): (Value, Value, Value)| {
            let what = "Plane.from_points";
            let (a, b, c) = (
                need_vec(&a, what)?,
                need_vec(&b, what)?,
                need_vec(&c, what)?,
            );
            Ok(Plane::new((b - a).cross(c - a), a))
        })?,
    )?;
    Ok(t)
}

/// A box lined up with the world's axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl Bounds {
    pub fn centered(center: Vec3, size: Vec3) -> Bounds {
        let h = size.abs() * 0.5;
        Bounds {
            min: center - h,
            max: center + h,
        }
    }

    pub fn contains(&self, p: Vec3) -> bool {
        p.cmpge(self.min).all() && p.cmple(self.max).all()
    }

    pub fn intersects(&self, o: &Bounds) -> bool {
        self.min.cmple(o.max).all() && self.max.cmpge(o.min).all()
    }

    /// Where a ray enters it (0 if it starts inside); `None` if it misses.
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        let dir = dir.normalize_or_zero();
        let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
        for i in 0..3 {
            let (o, d) = (origin[i], dir[i]);
            if d.abs() < 1e-9 {
                if o < self.min[i] || o > self.max[i] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((self.min[i] - o) / d, (self.max[i] - o) / d);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
            if t0 > t1 {
                return None;
            }
        }
        Some(t0)
    }
}

impl FromLua for Bounds {
    fn from_lua(value: Value, _: &Lua) -> mlua::Result<Self> {
        match value {
            Value::UserData(u) => u.borrow::<Bounds>().map(|b| *b),
            other => Err(err(format!(
                "a Bounds was expected, not a {}",
                other.type_name()
            ))),
        }
    }
}

impl UserData for Bounds {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("min", |_, b| Ok(to_lua_vec(b.min)));
        fields.add_field_method_get("max", |_, b| Ok(to_lua_vec(b.max)));
        fields.add_field_method_get("center", |_, b| Ok(to_lua_vec((b.min + b.max) * 0.5)));
        fields.add_field_method_get("size", |_, b| Ok(to_lua_vec(b.max - b.min)));
        fields.add_field_method_get("extents", |_, b| Ok(to_lua_vec((b.max - b.min) * 0.5)));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("contains", |_, b, p: Value| {
            Ok(b.contains(need_vec(&p, "Bounds:contains")?))
        });
        methods.add_method("intersects", |_, b, o: Bounds| Ok(b.intersects(&o)));
        // A bigger box holding this one and a point or another box.
        methods.add_method("encapsulate", |_, b, o: Value| {
            let o = match &o {
                Value::UserData(u) => *u.borrow::<Bounds>()?,
                v => {
                    let p = need_vec(v, "Bounds:encapsulate")?;
                    Bounds { min: p, max: p }
                }
            };
            Ok(Bounds {
                min: b.min.min(o.min),
                max: b.max.max(o.max),
            })
        });
        methods.add_method("expand", |_, b, by: Value| {
            let by = match number(&by) {
                Some(n) => Vec3::splat(n as f32),
                None => need_vec(&by, "Bounds:expand")?,
            } * 0.5;
            Ok(Bounds {
                min: b.min - by,
                max: b.max + by,
            })
        });
        methods.add_method("closest_point", |_, b, p: Value| {
            Ok(to_lua_vec(
                need_vec(&p, "Bounds:closest_point")?.clamp(b.min, b.max),
            ))
        });
        methods.add_method("distance", |_, b, p: Value| {
            let p = need_vec(&p, "Bounds:distance")?;
            Ok(p.distance(p.clamp(b.min, b.max)))
        });
        methods.add_method("raycast", |_, b, (o, d): (Value, Value)| {
            Ok(b.raycast(
                need_vec(&o, "Bounds:raycast")?,
                need_vec(&d, "Bounds:raycast")?,
            ))
        });
        methods.add_meta_method(MetaMethod::Eq, |_, b, o: Bounds| Ok(*b == o));
        methods.add_meta_method(MetaMethod::ToString, |_, b, ()| {
            Ok(format!(
                "Bounds(min ({}, {}, {}), max ({}, {}, {}))",
                b.min.x, b.min.y, b.min.z, b.max.x, b.max.y, b.max.z
            ))
        });
    }
}

pub fn bounds_library(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set(
        "new",
        lua.create_function(|_, (c, s): (Value, Option<Value>)| {
            let c = need_vec(&c, "Bounds.new")?;
            let s = s.as_ref().and_then(vec3).unwrap_or(Vec3::ZERO);
            Ok(Bounds::centered(c, s))
        })?,
    )?;
    t.set(
        "from_min_max",
        lua.create_function(|_, (a, b): (Value, Value)| {
            let what = "Bounds.from_min_max";
            let (a, b) = (need_vec(&a, what)?, need_vec(&b, what)?);
            Ok(Bounds {
                min: a.min(b),
                max: a.max(b),
            })
        })?,
    )?;
    // The smallest box around a list of points.
    t.set(
        "around",
        lua.create_function(|_, points: Table| {
            let mut b: Option<Bounds> = None;
            for p in points.sequence_values::<Value>() {
                let p = need_vec(&p?, "Bounds.around")?;
                b = Some(match b {
                    None => Bounds { min: p, max: p },
                    Some(b) => Bounds {
                        min: b.min.min(p),
                        max: b.max.max(p),
                    },
                });
            }
            Ok(b)
        })?,
    )?;
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angles_wrap_the_short_way() {
        assert_eq!(delta_angle(350.0, 10.0), 20.0);
        assert_eq!(delta_angle(10.0, 350.0), -20.0);
        assert_eq!(wrap(-1.0, 360.0), 359.0);
        assert_eq!(ping_pong(3.0, 2.0), 1.0);
        assert_eq!(ping_pong(5.0, 2.0), 1.0);
    }

    #[test]
    fn springs_reach_their_target_without_passing_it() {
        let (mut x, mut v) = (0.0, 0.0);
        for _ in 0..200 {
            (x, v) = smooth_damp(x, 10.0, v, 0.3, f64::INFINITY, 1.0 / 60.0);
            assert!(x <= 10.0);
        }
        assert!((x - 10.0).abs() < 1e-3, "{x}");
        let (x, _) = smooth_damp(0.0, 10.0, 0.0, 0.3, 1.0, 1.0);
        assert!(x <= 0.3 + 1e-9, "{x}");
    }

    #[test]
    fn colours_go_to_hsv_and_back() {
        for c in [
            Vec3::new(1.0, 0.5, 0.0),
            Vec3::new(0.2, 0.4, 0.9),
            Vec3::ONE,
        ] {
            let (h, s, v) = rgb_to_hsv(c);
            assert!(hsv_to_rgb(h, s, v).distance(c) < 1e-5, "{c}");
        }
        assert_eq!(
            parse_hex("#ff8800"),
            Some(Vec3::new(1.0, 136.0 / 255.0, 0.0))
        );
        assert_eq!(parse_hex("#fff"), Some(Vec3::ONE));
        assert_eq!(parse_hex("nope"), None);
    }

    #[test]
    fn generators_repeat_from_their_seed() {
        let (mut a, mut b) = (Rng::new(7), Rng::new(7));
        for _ in 0..100 {
            let x = a.value();
            assert!((0.0..1.0).contains(&x));
            assert_eq!(x, b.value());
            let i = a.integer(1, 6);
            assert!((1..=6).contains(&i));
            b.integer(1, 6);
            assert!(a.inside_unit_sphere().length() <= 1.0 + 1e-6);
            b.inside_unit_sphere();
        }
        assert_ne!(Rng::new(8).value(), Rng::new(7).value());
    }

    #[test]
    fn rays_meet_planes_and_boxes() {
        let floor = Plane::new(Vec3::Y, Vec3::ZERO);
        assert_eq!(floor.raycast(Vec3::new(0.0, 5.0, 0.0), -Vec3::Y), Some(5.0));
        assert_eq!(floor.raycast(Vec3::new(0.0, 5.0, 0.0), Vec3::Y), None);
        let b = Bounds::centered(Vec3::ZERO, Vec3::splat(2.0));
        assert_eq!(b.raycast(Vec3::new(-5.0, 0.0, 0.0), Vec3::X), Some(4.0));
        assert_eq!(b.raycast(Vec3::new(-5.0, 3.0, 0.0), Vec3::X), None);
        assert_eq!(b.raycast(Vec3::ZERO, Vec3::X), Some(0.0));
        assert!(b.contains(Vec3::splat(1.0)) && !b.contains(Vec3::splat(1.01)));
    }
}
