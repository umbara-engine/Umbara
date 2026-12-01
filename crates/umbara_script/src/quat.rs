//! `Quat`: rotations for scripts, as the engine keeps them (no gimbal lock, smooth blends).
//! `q * r` turns by `r` then `q`; `q * v` turns a vector. Angles are degrees, Euler angles in
//! the transform's order (Y, then X, then Z), so `Quat.from_euler(t.rotation)` is
//! `t.quaternion`.

use glam::{Quat, Vec3};
use mlua::{FromLua, Lua, MetaMethod, Table, UserData, UserDataFields, UserDataMethods, Value};

use crate::{euler_degrees, from_euler_degrees, to_lua_vec, vec3};

/// A rotation (unit quaternion) in a script.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LuaQuat(pub Quat);

impl FromLua for LuaQuat {
    fn from_lua(value: Value, _: &Lua) -> mlua::Result<Self> {
        match value {
            Value::UserData(u) => u.borrow::<LuaQuat>().map(|q| *q),
            other => Err(mlua::Error::runtime(format!(
                "a Quat was expected, not a {}",
                other.type_name()
            ))),
        }
    }
}

fn need_vec(v: &Value, what: &str) -> mlua::Result<Vec3> {
    vec3(v).ok_or_else(|| {
        mlua::Error::runtime(format!("{what} needs a vector (vector.create(x, y, z))"))
    })
}

const DEG: f32 = std::f32::consts::PI / 180.0;

impl UserData for LuaQuat {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("x", |_, q| Ok(q.0.x));
        fields.add_field_method_get("y", |_, q| Ok(q.0.y));
        fields.add_field_method_get("z", |_, q| Ok(q.0.z));
        fields.add_field_method_get("w", |_, q| Ok(q.0.w));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("inverse", |_, q, ()| Ok(LuaQuat(q.0.inverse())));
        methods.add_method("normalized", |_, q, ()| Ok(LuaQuat(q.0.normalize())));
        // Euler angles in degrees, as `transform.rotation` holds them.
        methods.add_method("to_euler", |_, q, ()| Ok(to_lua_vec(euler_degrees(q.0))));
        methods.add_method("dot", |_, q, r: LuaQuat| Ok(q.0.dot(r.0)));
        // Degrees between two rotations.
        methods.add_method("angle_to", |_, q, r: LuaQuat| {
            Ok(q.0.angle_between(r.0) / DEG)
        });
        // The axis it turns about, and by how many degrees.
        methods.add_method("to_angle_axis", |_, q, ()| {
            let (axis, angle) = q.0.normalize().to_axis_angle();
            Ok((angle / DEG, to_lua_vec(axis)))
        });
        methods.add_meta_method(MetaMethod::Mul, |lua, q, other: Value| match &other {
            Value::Vector(_) => Ok(to_lua_vec(q.0 * vec3(&other).unwrap_or_default())),
            Value::UserData(u) => {
                let r = *u.borrow::<LuaQuat>()?;
                Ok(Value::UserData(lua.create_userdata(LuaQuat(q.0 * r.0))?))
            }
            _ => Err(mlua::Error::runtime(
                "a Quat multiplies a Quat (turning by both) or a vector (turning it)",
            )),
        });
        methods.add_meta_method(MetaMethod::Eq, |_, q, r: LuaQuat| Ok(q.0 == r.0));
        methods.add_meta_method(MetaMethod::ToString, |_, q, ()| {
            Ok(format!("Quat({}, {}, {}, {})", q.0.x, q.0.y, q.0.z, q.0.w))
        });
    }
}

/// The `Quat` table: the ways to make one, and blends between two.
pub fn library(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("identity", LuaQuat(Quat::IDENTITY))?;
    t.set(
        "new",
        lua.create_function(|_, (x, y, z, w): (f32, f32, f32, f32)| {
            Ok(LuaQuat(Quat::from_xyzw(x, y, z, w).normalize()))
        })?,
    )?;
    t.set(
        "from_euler",
        lua.create_function(|_, v: Value| {
            Ok(LuaQuat(from_euler_degrees(need_vec(
                &v,
                "Quat.from_euler",
            )?)))
        })?,
    )?;
    t.set(
        "angle_axis",
        lua.create_function(|_, (degrees, axis): (f32, Value)| {
            let axis = need_vec(&axis, "Quat.angle_axis")?.normalize_or(Vec3::Y);
            Ok(LuaQuat(Quat::from_axis_angle(axis, degrees * DEG)))
        })?,
    )?;
    // Facing `forward` (an entity faces its -Z), its top towards `up` (+Y if not given).
    t.set(
        "look_rotation",
        lua.create_function(|_, (forward, up): (Value, Option<Value>)| {
            let f = need_vec(&forward, "Quat.look_rotation")?.normalize_or_zero();
            if f == Vec3::ZERO {
                return Ok(LuaQuat(Quat::IDENTITY));
            }
            let up = up.as_ref().and_then(vec3).unwrap_or(Vec3::Y);
            let up = if f.cross(up).length_squared() < 1e-8 {
                if f.cross(Vec3::Y).length_squared() < 1e-8 {
                    Vec3::Z
                } else {
                    Vec3::Y
                }
            } else {
                up
            };
            let right = f.cross(up).normalize();
            let up = right.cross(f);
            Ok(LuaQuat(Quat::from_mat3(&glam::Mat3::from_cols(
                right, up, -f,
            ))))
        })?,
    )?;
    // The shortest turn from one direction to another.
    t.set(
        "from_to",
        lua.create_function(|_, (a, b): (Value, Value)| {
            let a = need_vec(&a, "Quat.from_to")?.normalize_or_zero();
            let b = need_vec(&b, "Quat.from_to")?.normalize_or_zero();
            if a == Vec3::ZERO || b == Vec3::ZERO {
                return Ok(LuaQuat(Quat::IDENTITY));
            }
            Ok(LuaQuat(Quat::from_rotation_arc(a, b)))
        })?,
    )?;
    t.set(
        "slerp",
        lua.create_function(|_, (a, b, k): (LuaQuat, LuaQuat, f32)| {
            Ok(LuaQuat(a.0.slerp(b.0, k.clamp(0.0, 1.0))))
        })?,
    )?;
    // Turned from `a` towards `b` by at most `degrees`.
    t.set(
        "rotate_towards",
        lua.create_function(|_, (a, b, degrees): (LuaQuat, LuaQuat, f32)| {
            Ok(LuaQuat(a.0.rotate_towards(b.0, degrees.max(0.0) * DEG)))
        })?,
    )?;
    t.set(
        "angle",
        lua.create_function(|_, (a, b): (LuaQuat, LuaQuat)| Ok(a.0.angle_between(b.0) / DEG))?,
    )?;
    Ok(t)
}
