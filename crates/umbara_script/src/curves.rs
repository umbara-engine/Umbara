//! Curves and gradients in scripts: `Curve()` and `Gradient()` fields (set in the inspector)
//! and `Maths.curve` / `Maths.gradient`, evaluated along their span.

use glam::Vec3;
use mlua::{FromLua, Lua, Table, UserData, UserDataFields, UserDataMethods, Value};
use umbara_scene::components::Color;
use umbara_scene::curves::{Curve, CurveKey, Gradient, GradientKey};

use crate::{to_lua_vec, vec3};

/// A curve in a script.
#[derive(Clone, Debug, PartialEq)]
pub struct LuaCurve(pub Curve);

/// A gradient in a script.
#[derive(Clone, Debug, PartialEq)]
pub struct LuaGradient(pub Gradient);

impl FromLua for LuaCurve {
    fn from_lua(value: Value, _: &Lua) -> mlua::Result<Self> {
        match value {
            Value::UserData(u) => u.borrow::<LuaCurve>().map(|c| c.clone()),
            other => Err(mlua::Error::runtime(format!(
                "a Curve was expected, not a {}",
                other.type_name()
            ))),
        }
    }
}

impl FromLua for LuaGradient {
    fn from_lua(value: Value, _: &Lua) -> mlua::Result<Self> {
        match value {
            Value::UserData(u) => u.borrow::<LuaGradient>().map(|g| g.clone()),
            other => Err(mlua::Error::runtime(format!(
                "a Gradient was expected, not a {}",
                other.type_name()
            ))),
        }
    }
}

impl UserData for LuaCurve {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("smooth", |_, c| Ok(c.0.smooth));
        fields.add_field_method_get("keys", |lua, c| {
            let t = lua.create_table()?;
            for k in c.0.sorted() {
                t.push(lua.create_sequence_from([k.time, k.value])?)?;
            }
            Ok(t)
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("evaluate", |_, c, t: f32| Ok(c.0.evaluate(t)));
    }
}

impl UserData for LuaGradient {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("keys", |lua, g| {
            let t = lua.create_table()?;
            for k in &g.0.keys {
                let key = lua.create_table()?;
                key.push(k.time)?;
                key.push(to_lua_vec(Vec3::new(k.color.r, k.color.g, k.color.b)))?;
                key.push(k.opacity)?;
                t.push(key)?;
            }
            Ok(t)
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // Its colour and opacity at `t`.
        methods.add_method("evaluate", |_, g, t: f32| {
            let (c, a) = g.0.evaluate(t);
            Ok((to_lua_vec(Vec3::new(c.r, c.g, c.b)), a))
        });
    }
}

/// A curve from `{ {time, value}, … }` (from 0 to 1 when there are none).
pub fn curve_of(keys: Option<Table>, smooth: bool) -> mlua::Result<Curve> {
    let Some(keys) = keys else {
        let mut c = Curve::linear(0.0, 1.0);
        c.smooth = smooth;
        return Ok(c);
    };
    let mut out = Vec::new();
    for k in keys.sequence_values::<Table>() {
        let k = k?;
        out.push(CurveKey {
            time: k.get(1)?,
            value: k.get(2)?,
        });
    }
    Ok(Curve { keys: out, smooth })
}

/// A gradient from `{ {time, color, opacity?}, … }` (white when there are none).
pub fn gradient_of(keys: Option<Table>) -> mlua::Result<Gradient> {
    let Some(keys) = keys else {
        return Ok(Gradient::between(Color::WHITE, Color::WHITE));
    };
    let mut out = Vec::new();
    for k in keys.sequence_values::<Table>() {
        let k = k?;
        // A vector, or a Color() declaration (its default).
        let c = match k.get::<Value>(2)? {
            Value::Table(t) => vec3(&t.get::<Value>("default")?),
            v => vec3(&v),
        }
        .unwrap_or(Vec3::ONE);
        out.push(GradientKey {
            time: k.get(1)?,
            color: Color::rgb(c.x, c.y, c.z),
            opacity: k.get::<Option<f32>>(3)?.unwrap_or(1.0),
        });
    }
    Ok(Gradient { keys: out })
}

/// `engine.make_curve` and `engine.make_gradient`, for the field declarations and `Maths`.
pub fn register(lua: &Lua, engine: &Table, maths: &Table) -> mlua::Result<()> {
    let make_curve = lua.create_function(|_, (keys, smooth): (Option<Table>, Option<bool>)| {
        Ok(LuaCurve(curve_of(keys, smooth.unwrap_or(false))?))
    })?;
    let make_gradient =
        lua.create_function(|_, keys: Option<Table>| Ok(LuaGradient(gradient_of(keys)?)))?;
    engine.set("make_curve", make_curve.clone())?;
    engine.set("make_gradient", make_gradient.clone())?;
    maths.set("curve", make_curve)?;
    maths.set("gradient", make_gradient)?;
    Ok(())
}
