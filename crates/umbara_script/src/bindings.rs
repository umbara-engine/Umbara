//! The engine functions scripts reach through the prelude. They're made once, with the state,
//! and work on the frame that's running ([`FrameSlot`]): the scene and the input are theirs
//! only while a frame runs, and outside one they answer with an error.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::Rc;

use bevy_reflect::enums::{DynamicEnum, DynamicVariant};
use bevy_reflect::{GetPath, PartialReflect, ReflectRef};
use glam::{Quat, Vec3};
use mlua::{FromLua, FromLuaMulti, Function, IntoLuaMulti, Lua, Table, Value};
use umbara_scene::components::{
    AudioClipRef, Color, EntityId, MaterialRef, MeshRef, MeshRenderer, PhysicsMaterialRef,
    PostProfileRef, ScriptRef, ScriptSlot, Scripts, TextureRef, look_rotation,
};
use umbara_scene::prefab::{self, Prefab};
use umbara_scene::registry::{self, ComponentInfo};
use umbara_scene::{Entity, Scene};

use crate::actions::{ActionKind, ActionsState};
use crate::input::{Input, Phase, display_name};
use crate::quat::LuaQuat;
use crate::{Clock, Level, LogLine, euler_degrees, from_euler_degrees, to_lua_vec, vec3};

/// What the engine's functions work on while a frame runs.
pub(crate) struct Frame<'s, 'a> {
    pub scene: RefCell<&'s mut Scene>,
    pub input: &'a Input,
    pub actions: &'a RefCell<ActionsState>,
    pub logs: Rc<RefCell<Vec<LogLine>>>,
    pub prefabs: &'a HashMap<String, Prefab>,
    /// Made by `Scene.instantiate`: their scripts get instances after the frame.
    pub spawned: RefCell<Vec<EntityId>>,
    /// Entities to destroy, and from when (game time).
    pub destroy: &'a RefCell<Vec<(EntityId, f64)>>,
    pub clock: &'a RefCell<Clock>,
    pub time: f64,
    /// The scene's physics world.
    pub physics: &'a RefCell<umbara_physics::Physics>,
    /// What scripts ask of the audio engine.
    pub audio: &'a RefCell<crate::AudioState>,
    /// Gamepads' vibrations asked for.
    pub rumbles: &'a RefCell<Vec<crate::Rumble>>,
    /// The mistakes said once already.
    pub warned: &'a RefCell<std::collections::HashSet<String>>,
    /// The project's post-processing profiles (volumes' effects read them).
    pub post: &'a crate::PostProfiles,
    /// Animation components' playheads.
    pub anims: &'a RefCell<crate::animation::Animations>,
    /// The scene's navmesh and agents.
    pub nav: &'a RefCell<crate::navigation::Navigation>,
    /// The seconds of the step running (for character moves): the fixed step inside
    /// `physics_update`, the frame's otherwise.
    pub dt: std::cell::Cell<f32>,
    /// The prelude's API (to make entity and asset references for script fields).
    pub api: &'a Table,
    /// Script slots `remove_component` emptied: their instances go at the frame's end.
    pub removed: RefCell<Vec<(EntityId, usize)>>,
}

/// Where the engine's functions find the frame that's running: a frame (an `eval`, a
/// generator) is put here for as long as it runs ([`FrameSlot::run`]), nothing otherwise. The
/// functions are made once, with the state, and kept from frame to frame.
#[derive(Clone, Default)]
pub(crate) struct FrameSlot(Rc<Cell<Option<NonNull<()>>>>);

impl FrameSlot {
    /// Runs `body` with `frame` as the one the engine's functions work on. What was there
    /// before (nothing, or the frame running when this one nests in it) is put back after,
    /// a panic's unwinding included.
    pub fn run<R>(&self, frame: &Frame<'_, '_>, body: impl FnOnce() -> R) -> R {
        struct Restore<'c>(&'c Cell<Option<NonNull<()>>>, Option<NonNull<()>>);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let before = self.0.replace(Some(NonNull::from(frame).cast()));
        let _restore = Restore(&self.0, before);
        body()
    }

    /// An engine function: `body` gets the frame that's running. Called outside a frame (at
    /// a script's top level, as its file loads), it's an error.
    pub fn function<A, R>(
        &self,
        lua: &Lua,
        body: impl Fn(&Lua, &Frame<'_, '_>, A) -> mlua::Result<R> + 'static,
    ) -> mlua::Result<Function>
    where
        A: FromLuaMulti,
        R: IntoLuaMulti,
    {
        let slot = self.0.clone();
        lua.create_function(move |lua, args: A| {
            let Some(frame) = slot.get() else {
                return Err(mlua::Error::runtime(
                    "the game's functions are only there while it runs (in a script's \
                     functions, not as its file loads)",
                ));
            };
            // SAFETY: the slot holds a frame only inside `run`, which borrows that frame for
            // as long as it's there and puts back what was before when it ends (or unwinds),
            // so the frame is alive. Lua runs on this thread only (the state isn't `Send`),
            // and every reference to the frame is shared: what's changed in it goes through
            // its cells. `body` is given the frame for the call only (it can't keep it: its
            // lifetimes are any).
            #[allow(unsafe_code)]
            let frame = unsafe { frame.cast::<Frame<'_, '_>>().as_ref() };
            body(lua, frame, args)
        })
    }
}

impl Frame<'_, '_> {
    /// A warning in the console, the first time only: a mistake made every frame is said
    /// once.
    pub fn warn_once(&self, text: String) {
        if self.warned.borrow_mut().insert(text.clone()) {
            self.logs.borrow_mut().push(LogLine {
                level: Level::Warning,
                text,
            });
        }
    }

    /// An action by a name the project's input actions don't have: said once.
    fn check_action(&self, name: &str) {
        if self.actions.borrow().asset().find(name).is_none() {
            self.warn_once(format!(
                "Input: there's no action \"{name}\" in the project's input actions (Project \
                 Settings > Input): it's never pressed"
            ));
        }
    }
}

/// The entity a script refers to by number.
pub(crate) fn entity_of(s: &Scene, id: f64) -> Option<Entity> {
    s.entity(EntityId(id as u64))
}

/// A registered component by the name a script uses: "Light", "MeshRenderer" or
/// "Mesh Renderer", any case; or its type's, as a scene's file writes it ("Text3D" for the
/// "3D Text").
fn component_named(name: &str) -> Option<&'static ComponentInfo> {
    registry::components().iter().find(|c| {
        !c.hidden && c.name != "Script" && (same_name(c.name, name) || same_name(c.type_name, name))
    })
}

/// The same name, but for spaces and case ("UI Text", "uitext"), compared as they are (no
/// copies: scripts ask for components by name many times a frame).
fn same_name(a: &str, b: &str) -> bool {
    let mut x = a.chars().filter(|c| !c.is_whitespace());
    let mut y = b.chars().filter(|c| !c.is_whitespace());
    loop {
        match (x.next(), y.next()) {
            (None, None) => return true,
            (Some(p), Some(q)) if p.eq_ignore_ascii_case(&q) => {}
            _ => return false,
        }
    }
}

/// A component's field as a Lua value: numbers, booleans, vectors, colours and rotations
/// (as vectors), enums and asset references (as strings).
/// A colour's opacity by name: `alpha` is `color`'s, `shadow_alpha` is `shadow_color`'s
/// (`shadow_color_alpha` too, spelt out).
fn alpha_path(key: &str) -> Option<String> {
    if key == "alpha" || key == "color_alpha" {
        return Some("color.a".to_owned());
    }
    let k = key.strip_suffix("_alpha")?;
    Some(match k.strip_suffix("_color") {
        Some(name) => format!("{name}_color.a"),
        None => format!("{k}_color.a"),
    })
}

fn field_to_lua(lua: &Lua, f: &dyn PartialReflect) -> mlua::Result<Value> {
    if let Some(v) = f.try_downcast_ref::<f32>() {
        return Ok(Value::Number(f64::from(*v)));
    }
    if let Some(v) = f.try_downcast_ref::<bool>() {
        return Ok(Value::Boolean(*v));
    }
    if let Some(v) = f.try_downcast_ref::<u32>() {
        return Ok(Value::Number(f64::from(*v)));
    }
    if let Some(v) = f.try_downcast_ref::<EntityId>() {
        // An entity field (a joint's other body): its id, nil when empty.
        return Ok(if v.0 == 0 {
            Value::Nil
        } else {
            Value::Number(v.0 as f64)
        });
    }
    if let Some(v) = f.try_downcast_ref::<Vec3>() {
        return Ok(to_lua_vec(*v));
    }
    if let Some(c) = f.try_downcast_ref::<Color>() {
        return Ok(to_lua_vec(Vec3::new(c.r, c.g, c.b)));
    }
    // A colour with its opacity: its colour (the opacity is `alpha`, `<name>_alpha`).
    if let Some(c) = f.try_downcast_ref::<umbara_scene::components::Rgba>() {
        return Ok(to_lua_vec(Vec3::new(c.r, c.g, c.b)));
    }
    if let Some(q) = f.try_downcast_ref::<Quat>() {
        return Ok(to_lua_vec(euler_degrees(*q)));
    }
    if let Some(m) = f.try_downcast_ref::<MeshRef>() {
        return Ok(Value::String(lua.create_string(&m.0)?));
    }
    if let Some(t) = f.try_downcast_ref::<TextureRef>() {
        return Ok(Value::String(lua.create_string(&t.0)?));
    }
    if let Some(t) = f.try_downcast_ref::<MaterialRef>() {
        return Ok(Value::String(lua.create_string(&t.0)?));
    }
    if let Some(t) = f.try_downcast_ref::<PostProfileRef>() {
        return Ok(Value::String(lua.create_string(&t.0)?));
    }
    if let Some(t) = f.try_downcast_ref::<PhysicsMaterialRef>() {
        return Ok(Value::String(lua.create_string(&t.0)?));
    }
    if let Some(t) = f.try_downcast_ref::<AudioClipRef>() {
        return Ok(Value::String(lua.create_string(&t.0)?));
    }
    if let Some(t) = f.try_downcast_ref::<umbara_scene::components::FontRef>() {
        return Ok(Value::String(lua.create_string(&t.0)?));
    }
    if let Some(t) = f.try_downcast_ref::<umbara_scene::components::AnimationClipRef>() {
        return Ok(Value::String(lua.create_string(&t.0)?));
    }
    if let ReflectRef::Enum(e) = f.reflect_ref() {
        // Something or nothing: the thing, or nil.
        if is_option(f) {
            return match e.field_at(0) {
                Some(inner) => field_to_lua(lua, inner),
                None => Ok(Value::Nil),
            };
        }
        return Ok(Value::String(lua.create_string(e.variant_name())?));
    }
    // Text (a UI Text's), 2D sizes and places (a UI Rect's, as vectors with z 0), whole
    // numbers, lists of numbers (blend shapes' weights).
    if let Some(t) = f.try_downcast_ref::<String>() {
        return Ok(Value::String(lua.create_string(t)?));
    }
    if let Some(v) = f.try_downcast_ref::<glam::Vec2>() {
        return Ok(to_lua_vec(v.extend(0.0)));
    }
    if let Some(v) = f.try_downcast_ref::<i32>() {
        return Ok(Value::Number(f64::from(*v)));
    }
    if let Some(v) = f.try_downcast_ref::<u8>() {
        return Ok(Value::Number(f64::from(*v)));
    }
    if let Some(v) = f.try_downcast_ref::<u16>() {
        return Ok(Value::Number(f64::from(*v)));
    }
    if let Some(list) = f.try_downcast_ref::<Vec<f32>>() {
        let t = lua.create_table()?;
        for (i, v) in list.iter().enumerate() {
            t.set(i + 1, f64::from(*v))?;
        }
        return Ok(Value::Table(t));
    }
    // Texts (a dropdown's options): a copy, set again as a whole.
    if let Some(list) = f.try_downcast_ref::<Vec<String>>() {
        let t = lua.create_table()?;
        for (i, v) in list.iter().enumerate() {
            t.set(i + 1, v.as_str())?;
        }
        return Ok(Value::Table(t));
    }
    // Points (a Line Renderer's), curves and gradients.
    // A UI Line's points: vectors with z 0.
    if let Some(list) = f.try_downcast_ref::<Vec<glam::Vec2>>() {
        let t = lua.create_table()?;
        for (i, v) in list.iter().enumerate() {
            t.set(i + 1, to_lua_vec(v.extend(0.0)))?;
        }
        return Ok(Value::Table(t));
    }
    if let Some(list) = f.try_downcast_ref::<Vec<Vec3>>() {
        let t = lua.create_table()?;
        for (i, v) in list.iter().enumerate() {
            t.set(i + 1, to_lua_vec(*v))?;
        }
        return Ok(Value::Table(t));
    }
    if let Some(c) = f.try_downcast_ref::<umbara_scene::curves::Curve>() {
        return Ok(Value::UserData(
            lua.create_userdata(crate::curves::LuaCurve(c.clone()))?,
        ));
    }
    if let Some(g) = f.try_downcast_ref::<umbara_scene::curves::Gradient>() {
        return Ok(Value::UserData(
            lua.create_userdata(crate::curves::LuaGradient(g.clone()))?,
        ));
    }
    match f.reflect_ref() {
        // A reference by name (an asset's: an animator controller, a skin, a style sheet…):
        // what's in it.
        ReflectRef::TupleStruct(t) if t.field_len() == 1 => match t.field(0) {
            Some(inner) => field_to_lua(lua, inner),
            None => Ok(Value::Nil),
        },
        // Settings of their own (a particle system's noise, a wheel's friction): a table of
        // them (a copy; `component_get` hands out a live one).
        ReflectRef::Struct(s) => {
            let t = lua.create_table()?;
            for i in 0..s.field_len() {
                if let (Some(name), Some(field)) = (s.name_at(i), s.field_at(i)) {
                    t.set(name, field_to_lua(lua, field)?)?;
                }
            }
            Ok(Value::Table(t))
        }
        // Lists (bursts, a spline's points, a button's calls), arrays and pairs: a copy, set
        // again as a whole.
        ReflectRef::List(l) => sequence_to_lua(lua, l.iter()),
        ReflectRef::Array(a) => sequence_to_lua(lua, a.iter()),
        ReflectRef::Tuple(t) => sequence_to_lua(lua, t.iter_fields()),
        _ => Ok(Value::Nil),
    }
}

fn sequence_to_lua<'a>(
    lua: &Lua,
    items: impl Iterator<Item = &'a dyn PartialReflect>,
) -> mlua::Result<Value> {
    let t = lua.create_table()?;
    for (i, item) in items.enumerate() {
        t.set(i + 1, field_to_lua(lua, item)?)?;
    }
    Ok(Value::Table(t))
}

/// Whether a field is an `Option`.
fn is_option(f: &dyn PartialReflect) -> bool {
    f.reflect_type_path().starts_with("core::option::Option")
}

/// Whether a field is settings of their own (not a value such as a vector or a colour, which
/// are structs too): `component_get` hands it out live, its own fields read and set by name.
pub(crate) fn is_nested(f: &dyn PartialReflect) -> bool {
    matches!(f.reflect_ref(), ReflectRef::Struct(_))
        && f.try_downcast_ref::<Vec3>().is_none()
        && f.try_downcast_ref::<glam::Vec2>().is_none()
        && f.try_downcast_ref::<Color>().is_none()
        && f.try_downcast_ref::<umbara_scene::components::Rgba>()
            .is_none()
        && f.try_downcast_ref::<Quat>().is_none()
        && f.try_downcast_ref::<umbara_scene::curves::Curve>()
            .is_none()
        && f.try_downcast_ref::<umbara_scene::curves::Gradient>()
            .is_none()
}

/// Sets each of a struct's fields that `t` names (the others stay as they are). False when
/// one isn't there or doesn't take its value.
fn struct_from_lua(f: &mut dyn PartialReflect, t: &Table) -> bool {
    let bevy_reflect::ReflectMut::Struct(s) = f.reflect_mut() else {
        return false;
    };
    let mut ok = true;
    for pair in t.clone().pairs::<String, Value>() {
        let Ok((k, v)) = pair else {
            return false;
        };
        ok &= s
            .field_mut(&k)
            .is_some_and(|field| field_from_lua(field, &v));
    }
    ok
}

/// Sets a list from a Lua list: each item made like the one it replaces (or the last there
/// is), with what the Lua item names set on it. False for an item that doesn't fit, or a
/// new item in a list that has none to make it like.
fn list_from_lua(f: &mut dyn PartialReflect, t: &Table) -> bool {
    let bevy_reflect::ReflectMut::List(l) = f.reflect_mut() else {
        return false;
    };
    let mut items = Vec::new();
    for (i, v) in t.clone().sequence_values::<Value>().enumerate() {
        let Ok(v) = v else {
            return false;
        };
        let Some(like) = l.get(i).or_else(|| l.get(l.len().wrapping_sub(1))) else {
            return false;
        };
        let Ok(mut item) = like.reflect_clone() else {
            return false;
        };
        let fits = match &v {
            Value::Table(t) if is_nested(item.as_partial_reflect()) => {
                struct_from_lua(item.as_partial_reflect_mut(), t)
            }
            _ => field_from_lua(item.as_partial_reflect_mut(), &v),
        };
        if !fits {
            return false;
        }
        items.push(item);
    }
    l.drain();
    for item in items {
        l.push(item.into_partial_reflect());
    }
    true
}

/// Sets an array's (or a pair's) items from a Lua list of as many.
fn fixed_from_lua(f: &mut dyn PartialReflect, t: &Table) -> bool {
    let values: Vec<Value> = t
        .clone()
        .sequence_values::<Value>()
        .filter_map(Result::ok)
        .collect();
    match f.reflect_mut() {
        bevy_reflect::ReflectMut::Array(a) if a.len() == values.len() => values
            .iter()
            .enumerate()
            .all(|(i, v)| a.get_mut(i).is_some_and(|item| field_from_lua(item, v))),
        bevy_reflect::ReflectMut::Tuple(p) if p.field_len() == values.len() => values
            .iter()
            .enumerate()
            .all(|(i, v)| p.field_mut(i).is_some_and(|item| field_from_lua(item, v))),
        _ => false,
    }
}

/// Sets a component's field from a Lua value. False when the value doesn't fit.
fn field_from_lua(f: &mut dyn PartialReflect, v: &Value) -> bool {
    // NaN and infinities are no field's value (a camera's viewport or a spot angle clamped
    // with one panics, a collider's radius breaks the physics).
    if !is_finite_value(v) {
        return false;
    }
    let number = match v {
        Value::Number(n) => Some(*n),
        Value::Integer(n) => Some(*n as f64),
        _ => None,
    };
    if let Some(x) = f.try_downcast_mut::<f32>() {
        return number.map(|n| *x = n as f32).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<u32>() {
        return number
            .map(|n| *x = n.clamp(0.0, f64::from(u32::MAX)) as u32)
            .is_some();
    }
    if let Some(x) = f.try_downcast_mut::<EntityId>() {
        // An entity (its table's id), or nil for none.
        return match v {
            Value::Nil => {
                *x = EntityId(0);
                true
            }
            Value::Table(t) => t
                .get::<f64>("id")
                .map(|id| *x = EntityId(id as u64))
                .is_ok(),
            _ => number.map(|n| *x = EntityId(n as u64)).is_some(),
        };
    }
    if let Some(x) = f.try_downcast_mut::<bool>() {
        return match v {
            Value::Boolean(b) => {
                *x = *b;
                true
            }
            _ => false,
        };
    }
    if let Some(x) = f.try_downcast_mut::<Vec3>() {
        return vec3(v).map(|n| *x = n).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<Color>() {
        return vec3(v).map(|n| *x = Color::rgb(n.x, n.y, n.z)).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<umbara_scene::components::Rgba>() {
        return vec3(v)
            .map(|n| *x = umbara_scene::components::Rgba::new(n.x, n.y, n.z, x.a))
            .is_some();
    }
    if let Some(x) = f.try_downcast_mut::<Quat>() {
        return vec3(v).map(|n| *x = from_euler_degrees(n)).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<glam::Vec2>() {
        return vec3(v).map(|n| *x = n.truncate()).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<i32>() {
        return number
            .map(|n| *x = n.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32)
            .is_some();
    }
    if let Some(x) = f.try_downcast_mut::<u8>() {
        return number
            .map(|n| *x = n.round().clamp(0.0, 255.0) as u8)
            .is_some();
    }
    if let Some(x) = f.try_downcast_mut::<u16>() {
        return number
            .map(|n| *x = n.round().clamp(0.0, 65535.0) as u16)
            .is_some();
    }
    if let Some(x) = f.try_downcast_mut::<Vec<String>>() {
        let Value::Table(t) = v else {
            return false;
        };
        let read: Option<Vec<String>> = t
            .clone()
            .sequence_values::<Value>()
            .map(|p| match p {
                Ok(Value::String(s)) => Some(s.to_string_lossy()),
                Ok(Value::Number(n)) => Some(n.to_string()),
                Ok(Value::Integer(n)) => Some(n.to_string()),
                _ => None,
            })
            .collect();
        return read.map(|l| *x = l).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<Vec<glam::Vec2>>() {
        let Value::Table(t) = v else {
            return false;
        };
        let read: Option<Vec<glam::Vec2>> = t
            .clone()
            .sequence_values::<Value>()
            .map(|p| p.ok().as_ref().and_then(vec3).map(|v| v.truncate()))
            .collect();
        return read.map(|l| *x = l).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<Vec<Vec3>>() {
        let Value::Table(t) = v else {
            return false;
        };
        let read: Option<Vec<Vec3>> = t
            .clone()
            .sequence_values::<Value>()
            .map(|p| p.ok().as_ref().and_then(vec3))
            .collect();
        return read.map(|l| *x = l).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<umbara_scene::curves::Curve>() {
        if let Value::UserData(u) = v
            && let Ok(c) = u.borrow::<crate::curves::LuaCurve>()
        {
            *x = c.0.clone();
            return true;
        }
        return false;
    }
    if let Some(x) = f.try_downcast_mut::<umbara_scene::curves::Gradient>() {
        if let Value::UserData(u) = v
            && let Ok(g) = u.borrow::<crate::curves::LuaGradient>()
        {
            *x = g.0.clone();
            return true;
        }
        return false;
    }
    if let Some(x) = f.try_downcast_mut::<Vec<f32>>() {
        let Value::Table(t) = v else {
            return false;
        };
        let read: Option<Vec<f32>> = t
            .clone()
            .sequence_values::<f64>()
            .map(|n| n.ok().map(|n| n as f32))
            .collect();
        return read.map(|l| *x = l).is_some();
    }
    let text = match v {
        Value::String(s) => Some(s.to_string_lossy()),
        // Numbers become text too (a score in a UI Text).
        Value::Number(n) => Some(n.to_string()),
        Value::Integer(n) => Some(n.to_string()),
        _ => None,
    };
    if let Some(x) = f.try_downcast_mut::<String>() {
        return text.map(|t| *x = t).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<MeshRef>() {
        return text
            .map(|t| {
                *x = if t.is_empty() || t.contains(':') || t.contains('#') {
                    MeshRef::new(t)
                } else {
                    MeshRef::new(format!("builtin:{t}"))
                }
            })
            .is_some();
    }
    if let Some(x) = f.try_downcast_mut::<TextureRef>() {
        return text.map(|t| *x = TextureRef::new(t)).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<MaterialRef>() {
        return text.map(|t| *x = MaterialRef::new(t)).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<PostProfileRef>() {
        return text.map(|t| *x = PostProfileRef::new(t)).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<PhysicsMaterialRef>() {
        return text.map(|t| *x = PhysicsMaterialRef::new(t)).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<AudioClipRef>() {
        return text.map(|t| *x = AudioClipRef::new(t)).is_some();
    }
    if let Some(x) = f.try_downcast_mut::<umbara_scene::components::FontRef>() {
        return text
            .map(|t| *x = umbara_scene::components::FontRef::new(t))
            .is_some();
    }
    if let Some(x) = f.try_downcast_mut::<umbara_scene::components::AnimationClipRef>() {
        return text
            .map(|t| *x = umbara_scene::components::AnimationClipRef::new(t))
            .is_some();
    }
    // Something or nothing: nil empties it; a value goes in what's there.
    if is_option(f) {
        if matches!(v, Value::Nil) {
            return f
                .try_apply(&DynamicEnum::new("None", DynamicVariant::Unit))
                .is_ok();
        }
        return match f.reflect_mut() {
            bevy_reflect::ReflectMut::Enum(e) => e
                .field_at_mut(0)
                .is_some_and(|inner| field_from_lua(inner, v)),
            _ => false,
        };
    }
    if matches!(f.reflect_ref(), ReflectRef::Enum(_))
        && let Some(t) = text
    {
        return f
            .try_apply(&DynamicEnum::new(t, DynamicVariant::Unit))
            .is_ok();
    }
    match v {
        Value::Table(t) => {
            if is_nested(f) {
                return struct_from_lua(f, t);
            }
            match f.reflect_ref() {
                ReflectRef::List(_) => list_from_lua(f, t),
                ReflectRef::Array(_) | ReflectRef::Tuple(_) => fixed_from_lua(f, t),
                _ => false,
            }
        }
        // A reference by name: what goes in it.
        _ => match f.reflect_mut() {
            bevy_reflect::ReflectMut::TupleStruct(t) if t.field_len() == 1 => {
                t.field_mut(0).is_some_and(|inner| field_from_lua(inner, v))
            }
            _ => false,
        },
    }
}

/// What's said (once) when a script gives `what` a value that isn't a finite number.
fn not_finite(what: &str) -> String {
    format!("{what}: not a finite number (NaN or infinite), so it's left as it was")
}

/// Whether a script's value has no NaN or infinity in it: a number, a vector (or a colour),
/// anything else as it is (a table's fields are each checked as they're set).
fn is_finite_value(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.is_finite(),
        Value::Vector(_) => vec3(v).is_some_and(Vec3::is_finite),
        Value::Table(_) => vec3(v).is_none_or(Vec3::is_finite),
        _ => true,
    }
}

/// A vector a script gives `what` when its numbers are finite; when not, said once and none
/// (as transforms do: a velocity made from a zero vector normalized froze a body for good).
fn finite(f: &Frame, v: Vec3, what: &str) -> Option<Vec3> {
    if v.is_finite() {
        Some(v)
    } else {
        f.warn_once(not_finite(what));
        None
    }
}

/// A number a script gives `what` when finite; when not, said once and none.
fn finite_num<T: Into<f64> + Copy>(f: &Frame, n: T, what: &str) -> Option<T> {
    if n.into().is_finite() {
        Some(n)
    } else {
        f.warn_once(not_finite(what));
        None
    }
}

/// Puts the engine's functions in `engine`, working on the frames `slot` is given.
pub(crate) fn register(lua: &Lua, engine: &Table, slot: &FrameSlot) -> mlua::Result<()> {
    engine.set(
        "get",
        // The key borrowed (no string made each time), and the world matrix worked out only
        // for what's in the world's space: scripts read transforms all the time.
        slot.function(lua, |lua, f, (id, key): (f64, mlua::LuaString)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(Value::Nil);
            };
            let key = key.as_bytes();
            let local = match &key[..] {
                b"position" => Some(to_lua_vec(s.transform(e).position)),
                b"rotation" => Some(to_lua_vec(euler_degrees(s.transform(e).rotation))),
                b"scale" => Some(to_lua_vec(s.transform(e).scale)),
                b"quaternion" => Some(Value::UserData(
                    lua.create_userdata(LuaQuat(s.transform(e).rotation))?,
                )),
                _ => None,
            };
            if let Some(v) = local {
                return Ok(v);
            }
            let world = s.global_matrix(e);
            let (_, world_rot, world_pos) = world.to_scale_rotation_translation();
            Ok(match &key[..] {
                b"world_position" => to_lua_vec(world_pos),
                b"world_rotation" => to_lua_vec(euler_degrees(world_rot.normalize())),
                b"world_quaternion" => {
                    Value::UserData(lua.create_userdata(LuaQuat(world_rot.normalize()))?)
                }
                b"forward" => to_lua_vec(world_rot * Vec3::NEG_Z),
                b"right" => to_lua_vec(world_rot * Vec3::X),
                b"up" => to_lua_vec(world_rot * Vec3::Y),
                _ => Value::Nil,
            })
        })?,
    )?;
    engine.set(
        "set",
        slot.function(
            lua,
            |lua, f, (id, key, v): (f64, mlua::LuaString, Value)| {
                let mut s = f.scene.borrow_mut();
                let Some(e) = entity_of(&s, id) else {
                    return Ok(());
                };
                let bytes = key.as_bytes();
                let key = String::from_utf8_lossy(&bytes);
                // Only what's set in the world's space needs the parent's.
                let parent_rot = |s: &Scene| {
                    s.parent(e)
                        .map(|p| s.global_matrix(p).to_scale_rotation_translation().1)
                        .unwrap_or(Quat::IDENTITY)
                };
                // Rotations as quaternions.
                if key == "quaternion" || key == "world_quaternion" {
                    let Ok(LuaQuat(q)) = LuaQuat::from_lua(v, lua) else {
                        return Err(mlua::Error::runtime(format!(
                            "transform.{key} needs a Quat"
                        )));
                    };
                    if !q.is_finite() {
                        f.warn_once(not_finite(&format!("transform.{key}")));
                        return Ok(());
                    }
                    let q = if key == "quaternion" {
                        q
                    } else {
                        parent_rot(&s).inverse() * q
                    };
                    let mut t = s.transform(e);
                    t.rotation = q.normalize();
                    s.set_transform(e, t);
                    return Ok(());
                }
                let Some(v) = vec3(&v) else {
                    return Err(mlua::Error::runtime(format!(
                        "transform.{key} needs a vector (vector.create(x, y, z))"
                    )));
                };
                if !v.is_finite() {
                    f.warn_once(not_finite(&format!("transform.{key}")));
                    return Ok(());
                }
                let mut t = s.transform(e);
                match &*key {
                    "world_rotation" => {
                        t.rotation = (parent_rot(&s).inverse() * from_euler_degrees(v)).normalize();
                    }
                    "position" => t.position = v,
                    "rotation" => t.rotation = from_euler_degrees(v),
                    "scale" => t.scale = v,
                    "world_position" => {
                        let parent = s.parent(e).map(|p| s.global_matrix(p));
                        let local = parent.map_or(v, |m| m.inverse().transform_point3(v));
                        // Under a parent scaled to nothing there's no local place for it.
                        if !local.is_finite() {
                            f.warn_once(format!(
                                "transform.{key}: its parent is scaled to 0, so it's left as it was"
                            ));
                            return Ok(());
                        }
                        t.position = local;
                    }
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "transform.{other} can't be set"
                        )));
                    }
                }
                s.set_transform(e, t);
                Ok(())
            },
        )?,
    )?;
    // Points and directions between the entity's space and the world's.
    engine.set(
        "tf_apply",
        slot.function(lua, |_, f, (id, kind, v): (f64, String, Value)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(Value::Nil);
            };
            let v = need_vec(&v, &format!("transform:{kind}"))?;
            let m = s.global_matrix(e);
            let rot = m.to_scale_rotation_translation().1.normalize();
            Ok(to_lua_vec(match kind.as_str() {
                "transform_point" => m.transform_point3(v),
                "inverse_transform_point" => m.inverse().transform_point3(v),
                "transform_direction" => rot * v,
                "inverse_transform_direction" => rot.inverse() * v,
                "transform_vector" => m.transform_vector3(v),
                _ => m.inverse().transform_vector3(v),
            }))
        })?,
    )?;
    engine.set(
        "translate",
        slot.function(lua, |_, f, (id, v): (f64, Value)| {
            let mut s = f.scene.borrow_mut();
            if let (Some(e), Some(v)) = (entity_of(&s, id), vec3(&v)) {
                if !v.is_finite() {
                    f.warn_once(not_finite("transform:translate"));
                    return Ok(());
                }
                let mut t = s.transform(e);
                t.position += v;
                s.set_transform(e, t);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "rotate",
        slot.function(lua, |_, f, (id, v): (f64, Value)| {
            let mut s = f.scene.borrow_mut();
            if let (Some(e), Some(v)) = (entity_of(&s, id), vec3(&v)) {
                if !v.is_finite() {
                    f.warn_once(not_finite("transform:rotate"));
                    return Ok(());
                }
                let mut t = s.transform(e);
                t.rotation = (t.rotation * from_euler_degrees(v)).normalize();
                s.set_transform(e, t);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "look_at",
        slot.function(lua, |_, f, (id, target): (f64, Value)| {
            let mut s = f.scene.borrow_mut();
            if let (Some(e), Some(target)) = (entity_of(&s, id), vec3(&target)) {
                if !target.is_finite() {
                    f.warn_once(not_finite("transform:look_at"));
                    return Ok(());
                }
                let pos = s.global_matrix(e).transform_point3(Vec3::ZERO);
                if let Some(world_rot) = look_rotation(target - pos) {
                    let parent_rot = s
                        .parent(e)
                        .map(|p| s.global_matrix(p).to_scale_rotation_translation().1)
                        .unwrap_or(Quat::IDENTITY);
                    let mut t = s.transform(e);
                    t.rotation = parent_rot.inverse() * world_rot;
                    s.set_transform(e, t);
                }
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "get_name",
        slot.function(lua, |_, f, id: f64| {
            let s = f.scene.borrow();
            Ok(entity_of(&s, id).map(|e| s.name(e)).unwrap_or_default())
        })?,
    )?;
    engine.set(
        "set_name",
        slot.function(lua, |_, f, (id, name): (f64, String)| {
            let mut s = f.scene.borrow_mut();
            if let Some(e) = entity_of(&s, id) {
                s.set_name(e, &name);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "exists",
        slot.function(lua, |_, f, id: f64| {
            Ok(entity_of(&f.scene.borrow(), id).is_some())
        })?,
    )?;
    engine.set(
        "get_active",
        slot.function(lua, |_, f, (id, hierarchy): (f64, bool)| {
            let s = f.scene.borrow();
            Ok(entity_of(&s, id).is_some_and(|e| {
                if hierarchy {
                    s.active_in_hierarchy(e)
                } else {
                    s.is_active(e)
                }
            }))
        })?,
    )?;
    engine.set(
        "set_active",
        slot.function(lua, |_, f, (id, on): (f64, bool)| {
            f.physics.borrow_mut().mark_stale();
            let mut s = f.scene.borrow_mut();
            if let Some(e) = entity_of(&s, id) {
                s.set_active(e, on);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "get_tag",
        slot.function(lua, |_, f, id: f64| {
            let s = f.scene.borrow();
            Ok(entity_of(&s, id).map(|e| s.tag(e)).unwrap_or_default())
        })?,
    )?;
    engine.set(
        "set_tag",
        slot.function(lua, |_, f, (id, tag): (f64, String)| {
            let mut s = f.scene.borrow_mut();
            if let Some(e) = entity_of(&s, id) {
                s.set_tag(e, &tag);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "get_layer",
        slot.function(lua, |_, f, id: f64| {
            let s = f.scene.borrow();
            Ok(entity_of(&s, id).map(|e| s.layer(e)).unwrap_or(0))
        })?,
    )?;
    engine.set(
        "set_layer",
        slot.function(lua, |_, f, (id, layer): (f64, f64)| {
            if !(0.0..32.0).contains(&layer) {
                return Err(mlua::Error::runtime("a layer is a number from 0 to 31"));
            }
            let mut s = f.scene.borrow_mut();
            if let Some(e) = entity_of(&s, id) {
                s.set_layer(e, layer as u8);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "find_with_tag",
        slot.function(lua, |_, f, tag: String| {
            let s = f.scene.borrow();
            Ok(s.with_tag(&tag)
                .into_iter()
                .map(|e| s.id(e).0 as f64)
                .collect::<Vec<f64>>())
        })?,
    )?;
    engine.set(
        "parent",
        slot.function(lua, |_, f, id: f64| {
            let s = f.scene.borrow();
            Ok(entity_of(&s, id)
                .and_then(|e| s.parent(e))
                .map(|p| s.id(p).0 as f64))
        })?,
    )?;
    engine.set(
        "set_parent",
        slot.function(lua, |_, f, (id, parent): (f64, Option<f64>)| {
            f.physics.borrow_mut().mark_stale();
            let mut s = f.scene.borrow_mut();
            let Some(e) = entity_of(&s, id) else {
                return Ok(false);
            };
            let p = parent.and_then(|p| entity_of(&s, p));
            Ok(s.set_parent(e, p, None))
        })?,
    )?;
    engine.set(
        "children",
        slot.function(lua, |_, f, id: f64| {
            let s = f.scene.borrow();
            Ok(entity_of(&s, id)
                .map(|e| {
                    s.children(e)
                        .into_iter()
                        .map(|c| s.id(c).0 as f64)
                        .collect::<Vec<f64>>()
                })
                .unwrap_or_default())
        })?,
    )?;
    engine.set(
        "find",
        slot.function(lua, |_, f, name: String| {
            let s = f.scene.borrow();
            Ok(s.find(&name).map(|e| s.id(e).0 as f64))
        })?,
    )?;
    engine.set(
        "find_all",
        slot.function(lua, |_, f, name: String| {
            let s = f.scene.borrow();
            Ok(s.walk()
                .into_iter()
                .filter(|&e| s.has_name(e, &name))
                .map(|e| s.id(e).0 as f64)
                .collect::<Vec<f64>>())
        })?,
    )?;
    engine.set(
        "spawn",
        slot.function(lua, |_, f, (name, mesh): (String, Option<String>)| {
            f.physics.borrow_mut().mark_stale();
            let mut s = f.scene.borrow_mut();
            let e = s.spawn(&name, None);
            if let Some(mesh) = mesh {
                let r = if mesh.contains(':') || mesh.contains('#') {
                    mesh
                } else {
                    format!("builtin:{mesh}")
                };
                s.insert(e, MeshRenderer::with_mesh(&r));
            }
            Ok(s.id(e).0 as f64)
        })?,
    )?;
    engine.set(
        "instantiate",
        slot.function(
            lua,
            |_, f, (guid, position, rotation, parent): (String, Value, Value, Option<f64>)| {
                f.physics.borrow_mut().mark_stale();
                let Some(p) = f.prefabs.get(&guid) else {
                    return Err(mlua::Error::runtime(format!(
                        "the prefab {guid} isn't in the game"
                    )));
                };
                let mut s = f.scene.borrow_mut();
                // Under `parent`, its position and rotation then its own (local).
                let parent = parent.and_then(|p| entity_of(&s, p));
                let Some(e) = prefab::instantiate(&mut s, p, parent, None) else {
                    return Ok(None);
                };
                let mut t = s.transform(e);
                if let Some(at) = vec3(&position).and_then(|v| finite(f, v, "Scene.instantiate")) {
                    t.position = at;
                }
                if let Some(r) = vec3(&rotation).and_then(|v| finite(f, v, "Scene.instantiate")) {
                    t.rotation = from_euler_degrees(r);
                }
                s.set_transform(e, t);
                let id = s.id(e);
                f.spawned.borrow_mut().push(id);
                Ok(Some(id.0 as f64))
            },
        )?,
    )?;
    // A copy of an entity and what's under it, placed right after it (or under `parent`).
    engine.set(
        "clone_entity",
        slot.function(
            lua,
            |_, f, (id, position, rotation, parent): (f64, Value, Value, Option<f64>)| {
                f.physics.borrow_mut().mark_stale();
                let mut s = f.scene.borrow_mut();
                let Some(e) = entity_of(&s, id) else {
                    return Ok(None);
                };
                let Some(copy) = s.duplicate(e) else {
                    return Ok(None);
                };
                if let Some(p) = parent.and_then(|p| entity_of(&s, p)) {
                    s.set_parent(copy, Some(p), None);
                }
                let mut t = s.transform(copy);
                if let Some(at) = vec3(&position).and_then(|v| finite(f, v, "Scene.clone")) {
                    t.position = at;
                }
                if let Some(r) = vec3(&rotation).and_then(|v| finite(f, v, "Scene.clone")) {
                    t.rotation = from_euler_degrees(r);
                }
                s.set_transform(copy, t);
                let id = s.id(copy);
                f.spawned.borrow_mut().push(id);
                Ok(Some(id.0 as f64))
            },
        )?,
    )?;
    // Entities' ids: an entity's and those under it (in order), or every active one's.
    engine.set(
        "subtree_ids",
        slot.function(lua, |_, f, id: f64| {
            let s = f.scene.borrow();
            Ok(entity_of(&s, id).map_or_else(Vec::new, |e| {
                s.subtree(e).into_iter().map(|x| s.id(x).0 as f64).collect()
            }))
        })?,
    )?;
    engine.set(
        "walk_ids",
        slot.function(lua, |_, f, ()| {
            let s = f.scene.borrow();
            Ok(s.walk_active()
                .into_iter()
                .map(|e| s.id(e).0 as f64)
                .collect::<Vec<f64>>())
        })?,
    )?;
    // The ids given that are of entities active in the hierarchy, in hierarchy order: the
    // few with a script, without walking every entity.
    engine.set(
        "order_active",
        slot.function(lua, |_, f, ids: Vec<f64>| {
            let s = f.scene.borrow();
            let mut found: Vec<_> = ids
                .into_iter()
                .filter_map(|id| s.entity(EntityId(id as u64)))
                .filter(|&e| s.active_in_hierarchy(e))
                .collect();
            s.sort_in_hierarchy_order(&mut found);
            Ok(found
                .into_iter()
                .map(|e| s.id(e).0 as f64)
                .collect::<Vec<f64>>())
        })?,
    )?;
    // The scripts on an entity and under it, with their fields: for instances made at once
    // (Scene.instantiate's, so the caller can reach them the same frame).
    engine.set(
        "script_specs",
        slot.function(lua, |lua, f, id: f64| {
            let s = f.scene.borrow();
            let out = lua.create_table()?;
            let Some(root) = entity_of(&s, id) else {
                return Ok(out);
            };
            for e in s.subtree(root) {
                let Some(scripts) = s.get_ref::<Scripts>(e) else {
                    continue;
                };
                for (index, slot) in scripts.slots.iter().enumerate() {
                    if slot.script.is_none() {
                        continue;
                    }
                    let fields = lua.create_table()?;
                    for field in &slot.fields {
                        fields.set(
                            field.name.as_str(),
                            crate::value_to_lua(lua, f.api, &field.value)?,
                        )?;
                    }
                    let spec = lua.create_table()?;
                    spec.set("id", s.id(e).0 as f64)?;
                    spec.set("slot", index)?;
                    spec.set("guid", slot.script.guid())?;
                    spec.set("fields", fields)?;
                    out.push(spec)?;
                }
            }
            Ok(out)
        })?,
    )?;
    // The screen and cameras.
    engine.set(
        "screen_size",
        slot.function(lua, |_, f, ()| Ok((f.input.screen[0], f.input.screen[1])))?,
    )?;
    engine.set(
        "main_camera",
        slot.function(lua, |_, f, ()| {
            let s = f.scene.borrow();
            Ok(s.main_camera().map(|e| s.id(e).0 as f64))
        })?,
    )?;
    // A camera (the main one without an id) as it looks at the screen.
    let camera_view =
        |f: &Frame<'_, '_>, id: Option<f64>| -> mlua::Result<umbara_scene::camera::CameraView> {
            let s = f.scene.borrow();
            let e = match id {
                Some(id) => entity_of(&s, id),
                None => s.main_camera(),
            };
            e.filter(|&e| s.has::<umbara_scene::components::Camera>(e))
                .and_then(|e| umbara_scene::camera::CameraView::of(&s, e, f.input.screen))
                .ok_or_else(|| mlua::Error::runtime("there is no camera to look through"))
        };
    engine.set(
        "screen_to_ray",
        slot.function(lua, move |_, f, (x, y, cam): (f32, f32, Option<f64>)| {
            let (o, d) = camera_view(f, cam)?.screen_to_ray(x, y);
            Ok((to_lua_vec(o), to_lua_vec(d)))
        })?,
    )?;
    engine.set(
        "screen_to_world",
        slot.function(
            lua,
            move |_, f, (x, y, depth, cam): (f32, f32, f32, Option<f64>)| {
                Ok(to_lua_vec(
                    camera_view(f, cam)?.screen_to_world(x, y, depth),
                ))
            },
        )?,
    )?;
    engine.set(
        "world_to_screen",
        slot.function(lua, move |_, f, (p, cam): (Value, Option<f64>)| {
            let p =
                vec3(&p).ok_or_else(|| mlua::Error::runtime("a position (vector) is needed"))?;
            Ok(camera_view(f, cam)?.world_to_screen(p).map(to_lua_vec))
        })?,
    )?;
    engine.set(
        "probe_render",
        slot.function(lua, |_, f, id: f64| {
            let mut s = f.scene.borrow_mut();
            if let Some(e) = entity_of(&s, id) {
                let n = s
                    .get::<umbara_scene::components::ProbeRenders>(e)
                    .map_or(0, |r| r.0);
                s.insert(e, umbara_scene::components::ProbeRenders(n + 1));
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "trail_clear",
        slot.function(lua, |_, f, id: f64| {
            let mut s = f.scene.borrow_mut();
            if let Some(e) = entity_of(&s, id) {
                umbara_scene::lines::clear_trail(&mut s, e);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "scene_dont_destroy",
        slot.function(lua, |_, f, id: f64| {
            let mut s = f.scene.borrow_mut();
            if let Some(e) = entity_of(&s, id) {
                let root = s.root_of(e);
                s.insert(root, umbara_scene::Persistent);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "scene_unload",
        slot.function(lua, |_, f, name: String| {
            let s = f.scene.borrow();
            let gone: Vec<EntityId> = s
                .roots()
                .iter()
                .filter(|&&r| {
                    s.get::<umbara_scene::LoadedScene>(r)
                        .is_some_and(|l| l.0 == name)
                })
                .map(|&r| s.id(r))
                .collect();
            let n = gone.len();
            f.destroy
                .borrow_mut()
                .extend(gone.into_iter().map(|id| (id, f.time)));
            Ok(n > 0)
        })?,
    )?;
    engine.set(
        "scene_names",
        slot.function(lua, |_, f, ()| {
            let s = f.scene.borrow();
            let mut names = vec![s.name.clone()];
            for &r in s.roots() {
                if let Some(l) = s.get::<umbara_scene::LoadedScene>(r)
                    && !names.contains(&l.0)
                {
                    names.push(l.0);
                }
            }
            Ok(names)
        })?,
    )?;
    engine.set(
        "destroy",
        slot.function(lua, |_, f, (id, delay): (f64, Option<f64>)| {
            let at = f.time + delay.unwrap_or(0.0).max(0.0);
            f.destroy.borrow_mut().push((EntityId(id as u64), at));
            Ok(())
        })?,
    )?;
    // Components.
    engine.set(
        "component_known",
        lua.create_function(|_, name: String| Ok(component_named(&name).is_some()))?,
    )?;
    engine.set(
        "has_component",
        slot.function(lua, |_, f, (id, name): (f64, String)| {
            let s = f.scene.borrow();
            Ok(match (entity_of(&s, id), component_named(&name)) {
                (Some(e), Some(info)) => info.has(s.world(), e),
                _ => false,
            })
        })?,
    )?;
    let nested = engine.clone();
    engine.set(
        "component_get",
        slot.function(
            lua,
            move |lua, f, (id, name, key): (f64, String, String)| {
                let s = f.scene.borrow();
                let (Some(e), Some(info)) = (entity_of(&s, id), component_named(&name)) else {
                    return Ok(Value::Nil);
                };
                let mut out = Ok(Value::Nil);
                let mut live = false;
                info.edit(s.world(), e, &mut |c| {
                    let field = c
                        .reflect_path(key.as_str())
                        .ok()
                        .or_else(|| c.reflect_path(alpha_path(&key)?.as_str()).ok());
                    if let Some(field) = field {
                        live = is_nested(field);
                        if !live {
                            out = field_to_lua(lua, field);
                        }
                    }
                });
                drop(s);
                // Settings of its own: live, read and set through the component.
                if live {
                    let make: mlua::Function = nested.get("nested")?;
                    return make.call((id, name, key));
                }
                out
            },
        )?,
    )?;
    // The scene's own lighting (`Lighting.fog`, `Lighting.sky`…): read, or set (false when
    // it has no such setting or can't take that value).
    engine.set(
        "lighting",
        slot.function(lua, |lua, f, (op, key, v): (String, String, Value)| {
            use bevy_reflect::GetPath;
            let mut s = f.scene.borrow_mut();
            // The scene's realtime global illumination, on or off (a cinematic going from a
            // lit hall out into space).
            if key == "realtime_gi" {
                let gi = &mut s.settings.realtime_gi.enabled;
                if op == "get" {
                    return Ok(Value::Boolean(*gi));
                }
                return Ok(Value::Boolean(match v {
                    Value::Boolean(b) => {
                        *gi = b;
                        true
                    }
                    _ => false,
                }));
            }
            let lighting = &mut s.settings.lighting;
            if op == "get" {
                return match lighting.reflect_path(key.as_str()) {
                    Ok(f) => field_to_lua(lua, f.as_partial_reflect()),
                    Err(_) => Ok(Value::Nil),
                };
            }
            let ok = match lighting.reflect_path_mut(key.as_str()) {
                Ok(f) => field_from_lua(f.as_partial_reflect_mut(), &v),
                Err(_) => false,
            };
            Ok(Value::Boolean(ok))
        })?,
    )?;
    // Material properties: a mesh renderer's own (`id`), or every material's (`id` nil).
    engine.set(
        "material_prop",
        slot.function(
            lua,
            |lua, f, (id, op, name, a, b): (Option<f64>, String, String, Value, Option<f64>)| {
                use umbara_scene::{MaterialOverrides, ShaderValue};
                let mut s = f.scene.borrow_mut();
                let e = match id {
                    Some(id) => match entity_of(&s, id) {
                        Some(e) if s.has::<MeshRenderer>(e) => Some(e),
                        _ => return Ok(mlua::MultiValue::new()),
                    },
                    None => None,
                };
                let four = |v: &Value, w: f32| -> mlua::Result<[f32; 4]> {
                    let v = need_vec(v, &format!("{op} \"{name}\""))?;
                    Ok([v.x, v.y, v.z, w])
                };
                let value = match op.as_str() {
                    "number" => match a {
                        Value::Number(n) => Some(ShaderValue::Number(n as f32)),
                        Value::Integer(n) => Some(ShaderValue::Number(n as f32)),
                        Value::Boolean(b) => Some(ShaderValue::Number(if b { 1.0 } else { 0.0 })),
                        _ => {
                            return Err(mlua::Error::runtime(format!("\"{name}\" needs a number")));
                        }
                    },
                    "color" => Some(ShaderValue::Color(four(&a, b.unwrap_or(1.0) as f32)?)),
                    "vector" => Some(ShaderValue::Vector(four(&a, b.unwrap_or(0.0) as f32)?)),
                    "texture" => Some(ShaderValue::Texture(match a {
                        Value::String(g) => g.to_string_lossy(),
                        Value::Nil => String::new(),
                        _ => {
                            return Err(mlua::Error::runtime(format!(
                                "\"{name}\" needs a texture"
                            )));
                        }
                    })),
                    _ => None,
                };
                // NaN and infinities are no material's value (one blacks out what it draws).
                let finite = match &value {
                    Some(ShaderValue::Number(n)) => n.is_finite(),
                    Some(ShaderValue::Color(c) | ShaderValue::Vector(c)) => {
                        c.iter().all(|x| x.is_finite())
                    }
                    _ => true,
                };
                if !finite {
                    f.warn_once(not_finite(&format!("material \"{name}\"")));
                    return Ok(mlua::MultiValue::new());
                }
                // An entity's through the world as it is: the hierarchy doesn't change (what's
                // found by path stays found).
                let mut own;
                let map = match e {
                    Some(e) => {
                        if !s.has::<MaterialOverrides>(e) {
                            if op == "get" || op == "clear" {
                                return Ok(mlua::MultiValue::new());
                            }
                            s.insert(e, MaterialOverrides::default());
                        }
                        let Ok(o) = s.world().get::<&mut MaterialOverrides>(e) else {
                            return Ok(mlua::MultiValue::new());
                        };
                        own = o;
                        &mut own.0
                    }
                    None => &mut s.shader_globals,
                };
                if let Some(v) = value {
                    map.insert(name, v);
                    return Ok(mlua::MultiValue::new());
                }
                if op == "clear" {
                    if name.is_empty() {
                        map.clear();
                    } else {
                        map.remove(&name);
                    }
                    return Ok(mlua::MultiValue::new());
                }
                let out: Vec<Value> = match map.get(&name) {
                    None => Vec::new(),
                    Some(ShaderValue::Number(n)) => vec![Value::Number(f64::from(*n))],
                    Some(ShaderValue::Color(c) | ShaderValue::Vector(c)) => vec![
                        to_lua_vec(Vec3::new(c[0], c[1], c[2])),
                        Value::Number(f64::from(c[3])),
                    ],
                    Some(ShaderValue::Texture(t)) => vec![Value::String(lua.create_string(t)?)],
                };
                Ok(mlua::MultiValue::from_iter(out))
            },
        )?,
    )?;
    engine.set(
        "component_set",
        slot.function(
            lua,
            |_, f, (id, name, key, v): (f64, String, String, Value)| {
                let s = f.scene.borrow();
                let (Some(e), Some(info)) = (entity_of(&s, id), component_named(&name)) else {
                    return Ok(());
                };
                if !is_finite_value(&v) {
                    f.warn_once(not_finite(&format!("{name}.{key}")));
                    return Ok(());
                }
                // Whether it has the component, the component the field, and the field took it.
                let (mut found, mut field_found, mut ok) = (false, false, false);
                info.edit(s.world(), e, &mut |c| {
                    found = true;
                    // The key as it is (nothing made for it: this runs for every field a
                    // script sets), else as the colour's alpha it may name.
                    let path: Option<std::borrow::Cow<'_, str>> =
                        if c.reflect_path(key.as_str()).is_ok() {
                            Some(key.as_str().into())
                        } else {
                            alpha_path(&key).map(Into::into)
                        };
                    if let Some(path) = path
                        && let Ok(field) = c.reflect_path_mut(path.as_ref())
                    {
                        field_found = true;
                        ok = field_from_lua(field, &v);
                    }
                });
                match (found, field_found, ok) {
                    (_, _, true) => Ok(()),
                    (false, _, _) => Err(mlua::Error::runtime(format!(
                        "{} has no {name} to set {key} on (add_component(\"{name}\") first)",
                        s.name(e)
                    ))),
                    (true, false, _) => {
                        Err(mlua::Error::runtime(format!("{name} has no field {key}")))
                    }
                    (true, true, false) => Err(mlua::Error::runtime(format!(
                        "{name}.{key} can't be set to that value"
                    ))),
                }
            },
        )?,
    )?;
    engine.set(
        "volume_effect",
        slot.function(
            lua,
            move |lua, f, (id, op, effect, setting, v): (f64, String, String, String, Value)| {
                use umbara_scene::components::Volume;
                use umbara_scene::settings::{PostOverride, PostValue};
                let mut s = f.scene.borrow_mut();
                let Some(e) = entity_of(&s, id) else {
                    return Ok(Value::Nil);
                };
                let Some(mut volume) = s.get::<Volume>(e) else {
                    return Ok(Value::Nil);
                };
                let path = format!("{effect}.{setting}");
                match op.as_str() {
                    // What it has: what a script set, or its profile's.
                    "get" => {
                        let mut p = f.post.get(&volume.profile.0);
                        umbara_scene::volume::apply_overrides(&mut p, &volume.overrides);
                        use bevy_reflect::GetPath;
                        match p.reflect_path(path.as_str()) {
                            Ok(f) => field_to_lua(lua, f.as_partial_reflect()),
                            Err(_) => Ok(Value::Nil),
                        }
                    }
                    "set" => {
                        let value = match v {
                            Value::Boolean(b) => PostValue::Bool(b),
                            Value::Number(n) => PostValue::Number(n as f32),
                            Value::Integer(n) => PostValue::Number(n as f32),
                            Value::String(t) => PostValue::Choice(t.to_string_lossy()),
                            other => match vec3(&other) {
                                Some(v) => PostValue::Vector([v.x, v.y, v.z]),
                                None => return Ok(Value::Nil),
                            },
                        };
                        // NaN and infinities are no setting's value (an exposure of one
                        // blacks out the screen).
                        let finite = match &value {
                            PostValue::Number(n) => n.is_finite(),
                            PostValue::Vector(v) => v.iter().all(|x| x.is_finite()),
                            _ => true,
                        };
                        if !finite {
                            f.warn_once(not_finite(&format!("Volume {path}")));
                            return Ok(Value::Nil);
                        }
                        volume.overrides.retain(|o| o.path != path);
                        volume.overrides.push(PostOverride { path, value });
                        s.insert(e, volume);
                        Ok(Value::Nil)
                    }
                    // Back to its profile's: everything, an effect's, a setting.
                    _ => {
                        let prefix = format!("{effect}.");
                        volume.overrides.retain(|o| {
                            !(effect.is_empty()
                                || (setting.is_empty() && o.path.starts_with(&prefix))
                                || o.path == path)
                        });
                        s.insert(e, volume);
                        Ok(Value::Nil)
                    }
                }
            },
        )?,
    )?;
    engine.set(
        "add_component",
        slot.function(lua, |_, f, (id, name): (f64, String)| {
            f.physics.borrow_mut().mark_stale();
            let mut s = f.scene.borrow_mut();
            let (Some(e), Some(info)) = (entity_of(&s, id), component_named(&name)) else {
                return Ok(false);
            };
            if !info.has(s.world(), e) {
                info.insert_default(s.world_mut(), e);
            }
            Ok(true)
        })?,
    )?;
    engine.set(
        "remove_component",
        slot.function(lua, |_, f, (id, name): (f64, String)| {
            let mut s = f.scene.borrow_mut();
            if let (Some(e), Some(info)) = (entity_of(&s, id), component_named(&name)) {
                info.remove(s.world_mut(), e);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "add_script_slot",
        slot.function(lua, |_, f, (id, guid): (f64, String)| {
            let mut s = f.scene.borrow_mut();
            let Some(e) = entity_of(&s, id) else {
                return Ok(None);
            };
            let mut scripts = s.get::<Scripts>(e).unwrap_or_default();
            scripts.slots.push(ScriptSlot::new(ScriptRef::new(guid)));
            let index = scripts.slots.len() - 1;
            s.insert(e, scripts);
            Ok(Some(index))
        })?,
    )?;
    engine.set(
        "remove_script_slot",
        slot.function(lua, |_, f, (id, slot): (f64, usize)| {
            let mut s = f.scene.borrow_mut();
            let Some(e) = entity_of(&s, id) else {
                return Ok(());
            };
            let entity = s.id(e);
            // Emptied, not taken out: the slots after it keep their places (their instances
            // know them by them).
            if let Ok(mut sc) = s.world_mut().get::<&mut Scripts>(e)
                && let Some(x) = sc.slots.get_mut(slot)
            {
                *x = ScriptSlot {
                    enabled: false,
                    ..ScriptSlot::new(ScriptRef::default())
                };
                f.removed.borrow_mut().push((entity, slot));
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "slot_enabled",
        slot.function(lua, |_, f, (id, slot): (f64, usize)| {
            let s = f.scene.borrow();
            Ok(entity_of(&s, id).is_some_and(|e| crate::slot_enabled(&s, e, slot)))
        })?,
    )?;
    engine.set(
        "set_slot_enabled",
        slot.function(lua, |_, f, (id, slot, on): (f64, usize, bool)| {
            let mut s = f.scene.borrow_mut();
            if let Some(e) = entity_of(&s, id)
                && let Some(mut sc) = s.get::<Scripts>(e)
                && let Some(x) = sc.slots.get_mut(slot)
            {
                x.enabled = on;
                s.insert(e, sc);
            }
            Ok(())
        })?,
    )?;
    // Time.
    engine.set(
        "set_time_scale",
        slot.function(lua, |_, f, v: f64| {
            let mut clock = f.clock.borrow_mut();
            if v.is_finite() {
                clock.time_scale = v.max(0.0);
            } else {
                f.warn_once(not_finite("Time.time_scale"));
            }
            Ok(clock.time_scale)
        })?,
    )?;
    engine.set(
        "set_fixed_dt",
        slot.function(lua, |_, f, v: f64| {
            let mut clock = f.clock.borrow_mut();
            if v.is_finite() {
                clock.fixed_dt = v.clamp(0.001, 1.0);
            } else {
                f.warn_once(not_finite("Time.fixed_dt"));
            }
            Ok(clock.fixed_dt)
        })?,
    )?;
    // Input.
    let phase = |p: Option<String>| match p.as_deref() {
        Some("pressed") => Phase::Pressed,
        Some("released") => Phase::Released,
        _ => Phase::Down,
    };
    engine.set(
        "key",
        slot.function(lua, move |_, f, (name, p): (String, Option<String>)| {
            if !crate::input::is_key_name(&name) {
                f.warn_once(format!(
                    "Input.key: there's no key \"{name}\" (keys are named \"w\", \"space\", \
                     \"left\", \"shift\", \"f1\", \"mouse0\"…): it's never pressed"
                ));
            }
            Ok(f.input.key(&name, phase(p)))
        })?,
    )?;
    // Actions (the project's .uinput). Players and bindings count from 1 in Lua.
    engine.set(
        "input_read",
        slot.function(lua, |_, f, (name, player): (String, usize)| {
            f.check_action(&name);
            let (v, kind) = f.actions.borrow().value(player.saturating_sub(1), &name);
            let kind = match kind {
                ActionKind::Button => "button",
                ActionKind::Axis => "axis",
                ActionKind::Vector2 => "vector",
            };
            Ok((v.x, v.y, kind))
        })?,
    )?;
    engine.set(
        "input_state",
        slot.function(
            lua,
            |_, f, (name, player, which): (String, usize, String)| {
                f.check_action(&name);
                let a = f.actions.borrow();
                let p = player.saturating_sub(1);
                Ok(match which.as_str() {
                    "pressed" => a.pressed(p, &name),
                    "released" => a.released(p, &name),
                    _ => a.held(p, &name),
                })
            },
        )?,
    )?;
    engine.set(
        "input_map",
        slot.function(lua, |_, f, (name, what): (String, String)| {
            let mut a = f.actions.borrow_mut();
            Ok(match what.as_str() {
                "enable" => a.set_map_enabled(&name, true),
                "disable" => a.set_map_enabled(&name, false),
                "switch" => a.switch_map(&name),
                _ => a.map_enabled(&name),
            })
        })?,
    )?;
    engine.set(
        "input_scheme",
        slot.function(lua, |_, f, player: usize| {
            Ok(f.actions.borrow().scheme(player.saturating_sub(1)))
        })?,
    )?;
    engine.set(
        "input_players",
        slot.function(lua, |_, f, ()| Ok(f.actions.borrow().players()))?,
    )?;
    engine.set(
        "input_rebind",
        slot.function(
            lua,
            |_, f, (name, index, path, part): (String, usize, String, Option<String>)| {
                Ok(f.actions.borrow_mut().rebind(
                    &name,
                    index.saturating_sub(1),
                    part.as_deref().unwrap_or(""),
                    &path,
                ))
            },
        )?,
    )?;
    engine.set(
        "input_start_rebind",
        slot.function(
            lua,
            |_, f, (name, index, part): (String, usize, Option<String>)| {
                Ok(f.actions.borrow_mut().start_rebind(
                    &name,
                    index.saturating_sub(1),
                    part.as_deref().unwrap_or(""),
                ))
            },
        )?,
    )?;
    engine.set(
        "input_cancel_rebind",
        slot.function(lua, |_, f, ()| {
            f.actions.borrow_mut().cancel_rebind();
            Ok(())
        })?,
    )?;
    engine.set(
        "input_rebinding",
        slot.function(lua, |_, f, ()| Ok(f.actions.borrow().rebinding()))?,
    )?;
    engine.set(
        "input_reset",
        slot.function(lua, |_, f, name: Option<String>| {
            f.actions.borrow_mut().reset_bindings(name.as_deref());
            Ok(())
        })?,
    )?;
    engine.set(
        "input_binding",
        slot.function(
            lua,
            |_, f, (name, index, part, display): (String, usize, Option<String>, bool)| {
                let path = f.actions.borrow().binding_path(
                    &name,
                    index.saturating_sub(1),
                    part.as_deref().unwrap_or(""),
                );
                Ok(path.map(|p| if display { display_name(&p) } else { p }))
            },
        )?,
    )?;
    engine.set(
        "mouse_button",
        slot.function(lua, |_, f, n: usize| {
            Ok(f.input.buttons.get(n).copied().unwrap_or(false))
        })?,
    )?;
    engine.set(
        "mouse_position",
        slot.function(lua, |_, f, ()| Ok((f.input.mouse[0], f.input.mouse[1])))?,
    )?;
    engine.set(
        "mouse_delta",
        slot.function(lua, |_, f, ()| {
            Ok((f.input.mouse_delta[0], f.input.mouse_delta[1]))
        })?,
    )?;
    engine.set(
        "mouse_wheel",
        slot.function(lua, |_, f, ()| Ok(f.input.wheel))?,
    )?;
    engine.set(
        "gamepad_button",
        slot.function(
            lua,
            move |_, f, (name, p, index): (String, Option<String>, Option<usize>)| {
                Ok(f.input
                    .gamepad_button(index.unwrap_or(1).saturating_sub(1), &name, phase(p)))
            },
        )?,
    )?;
    engine.set(
        "gamepad_axis",
        slot.function(lua, |_, f, (name, index): (String, Option<usize>)| {
            Ok(f64::from(
                f.input
                    .gamepad_axis(index.unwrap_or(1).saturating_sub(1), &name),
            ))
        })?,
    )?;
    engine.set(
        "gamepad_rumble",
        slot.function(
            lua,
            move |_,
                  f,
                  (strong, weak, seconds, index): (
                f32,
                Option<f32>,
                Option<f32>,
                Option<usize>,
            )| {
                let clean = |v: f32| {
                    if v.is_finite() {
                        v.clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                };
                f.rumbles.borrow_mut().push(crate::Rumble {
                    pad: index.unwrap_or(1).saturating_sub(1),
                    strong: clean(strong),
                    weak: clean(weak.unwrap_or(strong)),
                    seconds: seconds.filter(|s| s.is_finite()).unwrap_or(0.1).max(0.0),
                });
                Ok(())
            },
        )?,
    )?;
    engine.set(
        "gamepad_connected",
        slot.function(lua, |_, f, index: Option<usize>| {
            Ok(f.input
                .gamepad(index.unwrap_or(1).saturating_sub(1))
                .is_some())
        })?,
    )?;
    register_physics(lua, engine, slot)?;
    register_terrain(lua, engine, slot)?;
    register_audio(lua, engine, slot)?;
    register_animation(lua, engine, slot)?;
    register_particles(lua, engine, slot)?;
    register_navigation(lua, engine, slot)?;
    engine.set(
        "log",
        slot.function(lua, move |_, f, (level, text): (String, String)| {
            let level = match level.as_str() {
                "warn" => Level::Warning,
                "error" => Level::Error,
                _ => Level::Info,
            };
            f.logs.borrow_mut().push(LogLine { level, text });
            Ok(())
        })?,
    )?;
    Ok(())
}

/// Navigation for scripts: the navmesh (`Navigation`) and agents (`self.agent`).
fn register_navigation(lua: &Lua, engine: &Table, slot: &FrameSlot) -> mlua::Result<()> {
    let points = |lua: &Lua, pts: &mut dyn Iterator<Item = Vec3>| -> mlua::Result<Value> {
        let t = lua.create_table()?;
        for (k, p) in pts.enumerate() {
            t.set(k + 1, to_lua_vec(p))?;
        }
        Ok(Value::Table(t))
    };
    engine.set(
        "nav_agent_get",
        slot.function(lua, move |lua, f, (id, key): (f64, String)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(Value::Nil);
            };
            let n = f.nav.borrow();
            let a = n.agent(e);
            Ok(match key.as_str() {
                "destination" => a
                    .and_then(|a| a.destination())
                    .or_else(|| n.pending_destination(e))
                    .map_or(Value::Nil, to_lua_vec),
                "arrived" => Value::Boolean(a.is_none_or(|a| a.arrived)),
                "reachable" => Value::Boolean(a.is_none_or(|a| a.reachable)),
                "velocity" => to_lua_vec(a.map_or(Vec3::ZERO, |a| a.vel)),
                "desired_velocity" => to_lua_vec(a.map_or(Vec3::ZERO, |a| a.desired)),
                "remaining_distance" => Value::Number(f64::from(
                    a.filter(|a| !a.arrived).map_or(0.0, |a| a.remaining()),
                )),
                "path" => match a {
                    Some(a) => points(lua, &mut a.corners().iter().map(|w| w.pos))?,
                    None => Value::Table(lua.create_table()?),
                },
                "on_navmesh" => Value::Boolean(a.is_some_and(|a| a.is_on_mesh())),
                "on_link" => Value::Boolean(
                    a.is_some_and(|a| matches!(a.state, umbara_nav::AgentState::OnLink { .. })),
                ),
                "link_progress" => Value::Number(match a.map(|a| a.state) {
                    Some(umbara_nav::AgentState::OnLink { t, .. }) => f64::from(t),
                    _ => 0.0,
                }),
                other => {
                    return Err(mlua::Error::runtime(format!("NavAgent has no \"{other}\"")));
                }
            })
        })?,
    )?;
    engine.set(
        "nav_agent_set_destination",
        slot.function(lua, move |_, f, (id, to): (f64, Value)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(());
            };
            let to = match to {
                Value::Nil => None,
                v => Some(need_vec(&v, "destination")?),
            };
            f.nav.borrow_mut().set_destination(&s, e, to);
            Ok(())
        })?,
    )?;
    engine.set(
        "nav_agent_warp",
        slot.function(lua, move |_, f, (id, to): (f64, Value)| {
            let to = need_vec(&to, "warp")?;
            let mut s = f.scene.borrow_mut();
            let Some(e) = entity_of(&s, id) else {
                return Ok(());
            };
            f.nav.borrow_mut().warp(&mut s, e, to);
            Ok(())
        })?,
    )?;
    let reach_of = |nav: &crate::navigation::Navigation, r: Option<f64>| {
        let s = nav.mesh().map(|m| m.settings).unwrap_or_default();
        let across = r.map_or(s.agent_radius * 4.0 + 1.0, |r| r as f32);
        Vec3::new(
            across,
            r.map_or(s.agent_height + s.max_climb, |r| r as f32),
            across,
        )
    };
    engine.set(
        "nav_ready",
        slot.function(lua, move |_, f, ()| Ok(f.nav.borrow().mesh().is_some()))?,
    )?;
    engine.set(
        "nav_path",
        slot.function(lua, move |lua, f, (from, to): (Value, Value)| {
            let from = need_vec(&from, "Navigation.path")?;
            let to = need_vec(&to, "Navigation.path")?;
            let n = f.nav.borrow();
            let Some(m) = n.mesh() else {
                return Ok(mlua::MultiValue::new());
            };
            let Some(p) = m.find_path(from, to, reach_of(&n, None)) else {
                return Ok(mlua::MultiValue::new());
            };
            Ok(mlua::MultiValue::from_iter([
                points(lua, &mut p.points.iter().map(|w| w.pos))?,
                Value::Boolean(p.complete),
            ]))
        })?,
    )?;
    engine.set(
        "nav_nearest",
        slot.function(lua, move |_, f, (p, reach): (Value, Option<f64>)| {
            let p = need_vec(&p, "Navigation.nearest")?;
            let n = f.nav.borrow();
            Ok(n.mesh()
                .and_then(|m| m.nearest(p, reach_of(&n, reach)))
                .map_or(Value::Nil, |(_, q)| to_lua_vec(q)))
        })?,
    )?;
    engine.set(
        "nav_raycast",
        slot.function(lua, move |lua, f, (from, to): (Value, Value)| {
            let from = need_vec(&from, "Navigation.raycast")?;
            let to = need_vec(&to, "Navigation.raycast")?;
            let n = f.nav.borrow();
            let Some((t, normal)) = n
                .mesh()
                .and_then(|m| m.raycast(from, to, reach_of(&n, None)))
            else {
                return Ok(Value::Nil);
            };
            let hit = lua.create_table()?;
            let p = from.lerp(to, t);
            let y = n.mesh().and_then(|m| m.height_at(p, 2.0)).unwrap_or(p.y);
            hit.set("position", to_lua_vec(Vec3::new(p.x, y, p.z)))?;
            hit.set("normal", to_lua_vec(normal))?;
            hit.set("distance", f64::from(from.distance(to) * t))?;
            Ok(Value::Table(hit))
        })?,
    )?;
    engine.set(
        "nav_random_point",
        slot.function(
            lua,
            move |_, f, (around, radius, seed): (Value, Option<f64>, f64)| {
                let around = match around {
                    Value::Nil => None,
                    v => Some((
                        need_vec(&v, "Navigation.random_point")?,
                        radius.unwrap_or(10.0) as f32,
                    )),
                };
                let n = f.nav.borrow();
                let mut state = (seed.to_bits() ^ 0x9e37_79b9_7f4a_7c15).max(1);
                let rand = move || {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 40) as f32 / (1u64 << 24) as f32
                };
                Ok(n.mesh()
                    .and_then(|m| m.random_point(around, rand))
                    .map_or(Value::Nil, to_lua_vec))
            },
        )?,
    )?;
    Ok(())
}

/// A force mode by the name scripts use.
fn force_mode(name: &str) -> mlua::Result<umbara_physics::ForceMode> {
    use umbara_physics::ForceMode;
    Ok(match name {
        "force" => ForceMode::Force,
        "impulse" => ForceMode::Impulse,
        "acceleration" => ForceMode::Acceleration,
        "velocity_change" => ForceMode::VelocityChange,
        other => {
            return Err(mlua::Error::runtime(format!(
                "unknown force mode \"{other}\" (force, impulse, acceleration or velocity_change)"
            )));
        }
    })
}

fn need_vec(v: &Value, what: &str) -> mlua::Result<Vec3> {
    vec3(v).ok_or_else(|| {
        mlua::Error::runtime(format!("{what} needs a vector (vector.create(x, y, z))"))
    })
}

/// A mask from a script: a number (Layers.mask), or all layers when nil.
fn mask_of(v: Option<f64>) -> u32 {
    v.map_or(u32::MAX, |m| m.clamp(0.0, f64::from(u32::MAX)) as u32)
}

/// A rotation from a script: a Quat, or Euler angles in degrees; none when nil.
fn rotation_of(v: &Option<Value>) -> mlua::Result<Quat> {
    match v {
        None | Some(Value::Nil) => Ok(Quat::IDENTITY),
        Some(Value::UserData(u)) => Ok(u.borrow::<LuaQuat>()?.0),
        Some(v) => vec3(v)
            .map(from_euler_degrees)
            .ok_or_else(|| mlua::Error::runtime("a rotation is a Quat or Euler angles (a vector)")),
    }
}

fn number_of(v: &Value, what: &str) -> mlua::Result<f32> {
    match v {
        Value::Number(n) => Ok(*n as f32),
        Value::Integer(n) => Ok(*n as f32),
        _ => Err(mlua::Error::runtime(format!("{what} needs a number"))),
    }
}

/// `physics_shape`'s arguments: what to do, the shape, where, its size and rotation, which
/// way and how far, and what it meets.
type ShapeQuery = (
    String,
    String,
    Value,
    Value,
    Option<Value>,
    Option<Value>,
    Option<f32>,
    Option<f64>,
    Option<bool>,
);

/// A hit as a table (`id` for the Lua side to turn into an entity).
fn hit_table(lua: &Lua, s: &Scene, h: &umbara_physics::Hit) -> mlua::Result<Value> {
    // Room for the `entity` the prelude adds too: it isn't grown (and rehashed) then.
    let t = lua.create_table_with_capacity(0, 5)?;
    t.set("id", s.id(h.entity).0 as f64)?;
    t.set("point", to_lua_vec(h.point))?;
    t.set("normal", to_lua_vec(h.normal))?;
    t.set("distance", h.distance)?;
    Ok(Value::Table(t))
}

/// The ground for scripts (`Terrain`): its heights, which way it faces and its layers'
/// shares anywhere over the terrains side by side, and brushes that change it while playing
/// (across their edges, as the editor's do).
fn register_terrain(lua: &Lua, engine: &Table, slot: &FrameSlot) -> mlua::Result<()> {
    use umbara_scene::terrain::{Brush, BrushOp, TerrainSet};
    engine.set(
        "terrain_height",
        slot.function(lua, move |_, f, (x, z): (f32, f32)| {
            Ok(TerrainSet::of(&f.scene.borrow()).height_at(x, z))
        })?,
    )?;
    engine.set(
        "terrain_normal",
        slot.function(lua, move |_, f, (x, z): (f32, f32)| {
            Ok(TerrainSet::of(&f.scene.borrow())
                .normal_at(x, z)
                .map(to_lua_vec))
        })?,
    )?;
    engine.set(
        "terrain_weights",
        slot.function(lua, move |lua, f, (x, z): (f32, f32)| {
            let set = TerrainSet::of(&f.scene.borrow());
            let Some(w) = set.weights_at(x, z) else {
                return Ok(Value::Nil);
            };
            let t = lua.create_table()?;
            for (i, v) in w.iter().enumerate() {
                t.set(i + 1, *v)?;
            }
            Ok(Value::Table(t))
        })?,
    )?;
    engine.set(
        "terrain_raycast",
        slot.function(
            lua,
            move |lua, f, (o, d, max): (Value, Value, Option<f32>)| {
                let o = need_vec(&o, "Terrain.raycast's origin")?;
                let d = need_vec(&d, "Terrain.raycast's direction")?;
                let s = f.scene.borrow();
                match TerrainSet::of(&s).raycast(o, d, max.unwrap_or(f32::MAX)) {
                    Some((p, e)) => {
                        let t = lua.create_table()?;
                        t.set("id", s.id(e).0 as f64)?;
                        t.set("point", to_lua_vec(p))?;
                        t.set("distance", (p - o).length())?;
                        Ok(Value::Table(t))
                    }
                    None => Ok(Value::Nil),
                }
            },
        )?,
    )?;
    engine.set(
        "terrain_brush",
        slot.function(
            lua,
            move |_,
                  f,
                  (op, at, radius, a, b, falloff): (
                String,
                Value,
                f32,
                Value,
                Option<f32>,
                Option<f32>,
            )| {
                let at = need_vec(&at, "Terrain's brush position")?;
                let set = TerrainSet::of(&f.scene.borrow());
                let number = |v: &Value, what: &str| -> mlua::Result<f32> {
                    match v {
                        Value::Number(n) => Ok(*n as f32),
                        Value::Integer(n) => Ok(*n as f32),
                        _ => Err(mlua::Error::runtime(format!("Terrain.{op} needs {what}"))),
                    }
                };
                let op = match op.as_str() {
                    "raise" => BrushOp::Raise(number(&a, "an amount (meters)")?),
                    "flatten" => BrushOp::Flatten {
                        height: number(&a, "a height (meters)")?,
                        strength: b.unwrap_or(1.0),
                    },
                    "smooth" => BrushOp::Smooth(match a {
                        Value::Nil => 0.5,
                        ref v => number(v, "a strength (0 to 1)")?,
                    }),
                    "noise" => BrushOp::Noise {
                        amount: number(&a, "an amount (meters)")?,
                        scale: b.unwrap_or(8.0),
                        seed: (at.x.to_bits() ^ at.z.to_bits().rotate_left(16)) | 1,
                    },
                    "paint" => {
                        let layer = match &a {
                            Value::String(name) => {
                                let name = name.to_str()?.to_string();
                                set.tile_at(at.x, at.z)
                                    .and_then(|t| {
                                        t.data
                                            .read()
                                            .ok()?
                                            .layers
                                            .iter()
                                            .position(|l| l.name == name)
                                    })
                                    .ok_or_else(|| {
                                        mlua::Error::runtime(format!(
                                            "Terrain.paint: no layer {name:?} here"
                                        ))
                                    })?
                            }
                            v => {
                                let n = number(v, "a layer (its number from 1, or its name)")?;
                                (n.round() as i64 - 1).clamp(0, 3) as usize
                            }
                        };
                        BrushOp::Paint {
                            layer,
                            strength: b.unwrap_or(1.0),
                        }
                    }
                    other => {
                        return Err(mlua::Error::runtime(format!("no terrain brush {other:?}")));
                    }
                };
                let changed = set.apply(&Brush {
                    center: glam::Vec2::new(at.x, at.z),
                    radius: radius.max(0.0),
                    falloff: falloff.unwrap_or(0.5).clamp(0.0, 1.0),
                    op,
                });
                Ok(!changed.is_empty())
            },
        )?,
    )?;
    Ok(())
}

/// Audio for scripts: an entity's Audio Source (`self.audio`) and one-shot sounds and the
/// game's volume (`Audio`). Scripts queue commands; the host's audio engine plays them after
/// the frame.
fn register_audio(lua: &Lua, engine: &Table, slot: &FrameSlot) -> mlua::Result<()> {
    use umbara_scene::audio::AudioCommand;
    engine.set(
        "audio_cmd",
        slot.function(lua, move |_, f, (id, what): (f64, String)| {
            let id = EntityId(id as u64);
            let c = match what.as_str() {
                "play" => AudioCommand::Play(id),
                "stop" => AudioCommand::Stop(id),
                "pause" => AudioCommand::Pause(id),
                _ => AudioCommand::Resume(id),
            };
            let mut a = f.audio.borrow_mut();
            // What scripts read back this frame, before the engine says.
            match c {
                AudioCommand::Play(id) | AudioCommand::Resume(id) => {
                    a.playing.insert(id);
                }
                AudioCommand::Stop(id) | AudioCommand::Pause(id) => {
                    a.playing.remove(&id);
                }
                _ => {}
            }
            a.commands.push(c);
            Ok(())
        })?,
    )?;
    // A synth's parameter moved ("set") or event fired ("trigger").
    engine.set(
        "audio_synth",
        slot.function(
            lua,
            move |_, f, (id, what, name, value): (f64, String, String, Value)| {
                let id = EntityId(id as u64);
                let value = match value {
                    Value::Number(n) => Some(n as f32),
                    Value::Integer(n) => Some(n as f32),
                    _ => None,
                };
                let c = match (what.as_str(), value) {
                    ("set", Some(value)) if value.is_finite() => {
                        AudioCommand::SetParam { id, name, value }
                    }
                    ("set", _) => {
                        return Err(mlua::Error::runtime(format!(
                            "audio:set(\"{name}\", value) takes a number"
                        )));
                    }
                    _ => AudioCommand::Trigger { id, name },
                };
                f.audio.borrow_mut().commands.push(c);
                Ok(())
            },
        )?,
    )?;
    // Fades: in (playing), out (stopping), or to a share of its volume.
    engine.set(
        "audio_fade",
        slot.function(
            lua,
            move |_, f, (id, kind, seconds, to): (f64, String, f32, Option<f32>)| {
                let id = EntityId(id as u64);
                // At once when its seconds aren't a time.
                let seconds = finite_num(f, seconds, "audio:fade").map_or(0.0, |s| s.max(0.0));
                let to = match to {
                    Some(v) => match finite_num(f, v, "audio:fade_to") {
                        Some(v) => Some(v),
                        None => return Ok(()),
                    },
                    None => None,
                };
                let mut a = f.audio.borrow_mut();
                let c = match kind.as_str() {
                    "in" => {
                        a.playing.insert(id);
                        AudioCommand::FadeIn(id, seconds)
                    }
                    "out" => {
                        a.playing.remove(&id);
                        AudioCommand::Fade {
                            id,
                            to: 0.0,
                            seconds,
                            stop: true,
                        }
                    }
                    _ => AudioCommand::Fade {
                        id,
                        to: to.unwrap_or(1.0).max(0.0),
                        seconds,
                        stop: false,
                    },
                };
                a.commands.push(c);
                Ok(())
            },
        )?,
    )?;
    // A bus's volume: set (over some seconds) and read.
    engine.set(
        "audio_bus",
        slot.function(
            lua,
            move |_, f, (name, volume, seconds): (String, Option<f64>, Option<f32>)| {
                let Some(bus) = umbara_scene::components::AudioBus::named(&name) else {
                    return Err(mlua::Error::runtime(format!(
                        "there is no audio bus \"{name}\" (effects, music, voice, interface)"
                    )));
                };
                let mut a = f.audio.borrow_mut();
                if let Some(v) = volume.and_then(|v| finite_num(f, v, "Audio.bus_volume")) {
                    let v = v.clamp(0.0, 1.0);
                    let seconds = seconds
                        .and_then(|s| finite_num(f, s, "Audio.bus_volume"))
                        .map(|s| s.max(0.0));
                    a.buses.insert(bus, v);
                    a.commands.push(AudioCommand::Bus {
                        bus,
                        volume: v as f32,
                        seconds: seconds.unwrap_or(0.0),
                    });
                }
                Ok(a.buses.get(&bus).copied().unwrap_or(1.0))
            },
        )?,
    )?;
    engine.set(
        "audio_playing",
        slot.function(lua, move |_, f, id: f64| {
            Ok(f.audio.borrow().playing.contains(&EntityId(id as u64)))
        })?,
    )?;
    // Where a source is in its clip, and how long the clip is; moving it.
    engine.set(
        "audio_time",
        slot.function(lua, move |_, f, (id, to): (f64, Option<f32>)| {
            let id = EntityId(id as u64);
            let mut a = f.audio.borrow_mut();
            if let Some(to) = to {
                a.commands.push(AudioCommand::Seek(id, to.max(0.0)));
                if let Some(t) = a.times.get_mut(&id) {
                    t.0 = f64::from(to.max(0.0));
                }
            }
            Ok(a.times.get(&id).copied().unwrap_or((0.0, 0.0)))
        })?,
    )?;
    // A bus's effects: a filter, and reverb.
    engine.set(
        "audio_bus_effect",
        slot.function(
            lua,
            move |_,
                  f,
                  (name, kind, a1, a2, a3, seconds): (
                String,
                String,
                Option<f32>,
                Option<f32>,
                Option<f32>,
                Option<f32>,
            )| {
                use umbara_scene::audio::BusFilter;
                let Some(bus) = umbara_scene::components::AudioBus::named(&name) else {
                    return Err(mlua::Error::runtime(format!(
                        "there is no audio bus \"{name}\" (effects, music, voice, interface)"
                    )));
                };
                let seconds = seconds.unwrap_or(0.0);
                let c = match kind.as_str() {
                    "reverb" => AudioCommand::BusReverb {
                        bus,
                        mix: a1.unwrap_or(0.3),
                        room: a2.unwrap_or(0.6),
                        damping: a3.unwrap_or(0.5),
                        seconds,
                    },
                    "lowpass" | "highpass" | "off" => AudioCommand::BusFilter {
                        bus,
                        filter: match kind.as_str() {
                            "lowpass" => BusFilter::LowPass,
                            "highpass" => BusFilter::HighPass,
                            _ => BusFilter::Off,
                        },
                        cutoff: a1.unwrap_or(if kind == "lowpass" { 800.0 } else { 1500.0 }),
                        resonance: a2.unwrap_or(0.0),
                        seconds,
                    },
                    other => {
                        return Err(mlua::Error::runtime(format!(
                            "no such filter: \"{other}\" (\"lowpass\" or \"highpass\")"
                        )));
                    }
                };
                f.audio.borrow_mut().commands.push(c);
                Ok(())
            },
        )?,
    )?;
    engine.set(
        "audio_one_shot",
        slot.function(
            lua,
            move |_,
                  f,
                  (id, clip, at, volume, pitch, params): (
                Option<f64>,
                String,
                Value,
                Option<f32>,
                Option<f32>,
                Option<Table>,
            )| {
                let at = match &at {
                    Value::Nil => None,
                    v => Some(need_vec(v, "Audio.play_clip_at's position")?),
                };
                // A synth's parameters to start with: { rpm = 3000, throttle = 1 }.
                let mut start = Vec::new();
                if let Some(t) = params {
                    for pair in t.pairs::<String, f32>() {
                        let (k, v) = pair.map_err(|_| {
                            mlua::Error::runtime(
                                "a synth's parameters are names and numbers: { pitch = 2 }",
                            )
                        })?;
                        start.push((k, v));
                    }
                    start.sort_by(|a, b| a.0.cmp(&b.0));
                }
                if let Some(id) = id
                    && entity_of(&f.scene.borrow(), id).is_none()
                {
                    return Ok(());
                }
                f.audio.borrow_mut().commands.push(AudioCommand::OneShot {
                    clip,
                    from: id.map(|i| EntityId(i as u64)),
                    at,
                    volume: volume
                        .and_then(|v| finite_num(f, v, "Audio.play_clip's volume"))
                        .map_or(1.0, |v| v.max(0.0)),
                    // Above nothing (a pitch of 0 or less plays nothing, or backwards).
                    pitch: pitch
                        .and_then(|p| finite_num(f, p, "Audio.play_clip's pitch"))
                        .map_or(1.0, |p| p.max(0.01)),
                    params: start,
                });
                Ok(())
            },
        )?,
    )?;
    engine.set(
        "audio_volume",
        slot.function(lua, move |_, f, v: Option<f32>| {
            let mut a = f.audio.borrow_mut();
            if let Some(v) = v.and_then(|v| finite_num(f, v, "Audio.volume")) {
                a.volume = v.clamp(0.0, 1.0);
            }
            Ok(a.volume)
        })?,
    )?;
    Ok(())
}

/// Particles for scripts: an entity's Particle System (`self.particles`): play, stop, emit,
/// clear; how many are alive and whether it's emitting.
fn register_particles(lua: &Lua, engine: &Table, slot: &FrameSlot) -> mlua::Result<()> {
    use umbara_scene::particles;
    engine.set(
        "particles_cmd",
        slot.function(
            lua,
            |_, f, (id, what, n, with): (f64, String, Option<f64>, Option<Table>)| {
                // What to emit with, read before the scene is borrowed: a table read through
                // its metamethods (a transform: `emit(10, other.transform)`) reads the scene,
                // and did so while it was borrowed here, a panic.
                let with = with.map(|t| {
                    let v = |k: &str| t.get::<Value>(k).ok().as_ref().and_then(vec3);
                    let num = |k: &str| t.get::<Option<f32>>(k).ok().flatten();
                    let color = v("color")
                        .map(|c| (Color::rgb(c.x, c.y, c.z), num("alpha").unwrap_or(1.0)));
                    particles::EmitParams {
                        position: v("position"),
                        velocity: v("velocity"),
                        color,
                        size: num("size"),
                        lifetime: num("lifetime"),
                    }
                });
                let mut s = f.scene.borrow_mut();
                let Some(e) = entity_of(&s, id) else {
                    return Ok(());
                };
                if what == "emit" {
                    let n = n.unwrap_or(1.0).clamp(0.0, 100_000.0) as u32;
                    match with {
                        Some(p) => particles::emit_with(&mut s, e, n, p),
                        None => particles::emit(&mut s, e, n),
                    }
                    return Ok(());
                }
                if let Some(mut p) = particles::state_mut(&mut s, e) {
                    match what.as_str() {
                        "play" => {
                            p.paused = false;
                            p.play();
                        }
                        "stop" => p.stop(),
                        "pause" => p.paused = true,
                        "resume" => p.paused = false,
                        _ => p.clear(),
                    }
                }
                Ok(())
            },
        )?,
    )?;
    engine.set(
        "particles_get",
        slot.function(lua, |_, f, (id, what): (f64, String)| {
            let s = f.scene.borrow();
            let state = entity_of(&s, id).and_then(|e| s.get_ref::<particles::Particles>(e));
            Ok(match what.as_str() {
                "count" => Value::Number(state.map_or(0.0, |p| p.alive() as f64)),
                "is_playing" => Value::Boolean(state.as_ref().is_some_and(|p| p.playing)),
                "is_paused" => Value::Boolean(state.as_ref().is_some_and(|p| p.paused)),
                "is_alive" => {
                    Value::Boolean(state.as_ref().is_some_and(|p| p.playing || p.alive() > 0))
                }
                _ => Value::Nil,
            })
        })?,
    )?;
    Ok(())
}

/// Animation for scripts: an entity's Animation component (`self.animation`): play, stop,
/// pause, resume, its time and length.
fn register_animation(lua: &Lua, engine: &Table, slot: &FrameSlot) -> mlua::Result<()> {
    engine.set(
        "anim_cmd",
        slot.function(lua, move |_, f, (id, what): (f64, String)| {
            let s = f.scene.borrow();
            let mut a = f.anims.borrow_mut();
            let Some(head) = a.head(&s, EntityId(id as u64)) else {
                return Ok(());
            };
            match what.as_str() {
                "play" => {
                    head.time = 0.0;
                    head.playing = true;
                }
                "stop" => {
                    head.time = 0.0;
                    head.playing = false;
                    head.dirty = true;
                }
                "pause" => head.playing = false,
                _ => head.playing = true,
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "anim_get",
        slot.function(lua, move |_, f, (id, key): (f64, String)| {
            let s = f.scene.borrow();
            let mut a = f.anims.borrow_mut();
            let Some(head) = a.head(&s, EntityId(id as u64)).cloned() else {
                return Ok(Value::Nil);
            };
            Ok(match key.as_str() {
                "time" => Value::Number(f64::from(head.time)),
                "is_playing" => Value::Boolean(head.playing),
                "length" => Value::Number(f64::from(a.length(&head.clip).unwrap_or(0.0))),
                _ => Value::Nil,
            })
        })?,
    )?;
    engine.set(
        "animator_set",
        slot.function(lua, move |_, f, (id, name, v): (f64, String, Value)| {
            let s = f.scene.borrow();
            let mut a = f.anims.borrow_mut();
            let Some((c, run)) = a.run(&s, EntityId(id as u64)) else {
                return Ok(false);
            };
            if !c.parameters.iter().any(|p| p.name == name) {
                return Err(mlua::Error::runtime(format!(
                    "the animator has no parameter \"{name}\""
                )));
            }
            let value = match v {
                Value::Boolean(b) => f32::from(u8::from(b)),
                Value::Integer(i) => i as f32,
                Value::Number(n) => n as f32,
                _ => 1.0,
            };
            run.params.insert(name, value);
            Ok(true)
        })?,
    )?;
    engine.set(
        "animator_get",
        slot.function(lua, move |lua, f, (id, key): (f64, String)| {
            let s = f.scene.borrow();
            let mut a = f.anims.borrow_mut();
            let Some((c, run)) = a.run(&s, EntityId(id as u64)) else {
                return Ok(Value::Nil);
            };
            if key == "@state" {
                let name = run.state_name(c, 0).unwrap_or("");
                return Ok(Value::String(lua.create_string(name)?));
            }
            Ok(run
                .params
                .get(&key)
                .map_or(Value::Nil, |v| Value::Number(f64::from(*v))))
        })?,
    )?;
    // A layer by name or number (the base one when nil).
    let layer_name = |v: &Value| -> String {
        match v {
            Value::String(s) => s.to_string_lossy(),
            Value::Integer(i) => i.to_string(),
            Value::Number(n) => (*n as i64).to_string(),
            _ => String::new(),
        }
    };
    engine.set(
        "animator_play",
        slot.function(
            lua,
            move |_, f, (id, state, layer): (f64, String, Value)| {
                let s = f.scene.borrow();
                let mut a = f.anims.borrow_mut();
                Ok(a.animator_crossfade(&s, EntityId(id as u64), &layer_name(&layer), &state, 0.0))
            },
        )?,
    )?;
    engine.set(
        "animator_crossfade",
        slot.function(
            lua,
            move |_, f, (id, state, duration, layer): (f64, String, f32, Value)| {
                let s = f.scene.borrow();
                let mut a = f.anims.borrow_mut();
                Ok(a.animator_crossfade(
                    &s,
                    EntityId(id as u64),
                    &layer_name(&layer),
                    &state,
                    duration,
                ))
            },
        )?,
    )?;
    engine.set(
        "animator_state",
        slot.function(lua, move |lua, f, (id, layer): (f64, Value)| {
            let s = f.scene.borrow();
            let mut a = f.anims.borrow_mut();
            let Some((c, run)) = a.run(&s, EntityId(id as u64)) else {
                return Ok(Value::Nil);
            };
            let name = c
                .layer_index(&layer_name(&layer))
                .and_then(|l| run.state_name(c, l));
            Ok(match name {
                Some(n) => Value::String(lua.create_string(n)?),
                None => Value::Nil,
            })
        })?,
    )?;
    engine.set(
        "animator_info",
        slot.function(lua, move |lua, f, (id, layer): (f64, Value)| {
            let s = f.scene.borrow();
            let mut a = f.anims.borrow_mut();
            let Some(i) = a.animator_info(&s, EntityId(id as u64), &layer_name(&layer)) else {
                return Ok(Value::Nil);
            };
            let t = lua.create_table()?;
            t.set("name", i.name)?;
            t.set("time", i.time)?;
            t.set("length", i.length)?;
            t.set("normalized_time", i.normalized_time)?;
            t.set("looping", i.looping)?;
            t.set("speed", i.speed)?;
            t.set("in_transition", i.in_transition)?;
            t.set("transition_progress", i.transition_progress)?;
            t.set("previous", i.previous)?;
            Ok(Value::Table(t))
        })?,
    )?;
    engine.set(
        "animator_layer_weight",
        slot.function(
            lua,
            move |_, f, (id, layer, w): (f64, Value, Option<f32>)| {
                let s = f.scene.borrow();
                let mut a = f.anims.borrow_mut();
                let Some((c, run)) = a.run(&s, EntityId(id as u64)) else {
                    return Ok(None);
                };
                let Some(l) = c.layer_index(&layer_name(&layer)) else {
                    return Err(mlua::Error::runtime(format!(
                        "the animator has no layer {}",
                        layer_name(&layer)
                    )));
                };
                if let Some(w) = w {
                    run.set_weight(l, w);
                }
                Ok(Some(run.weight(c, l)))
            },
        )?,
    )?;
    engine.set(
        "anim_crossfade",
        slot.function(
            lua,
            move |_, f, (id, clip, duration): (f64, String, f32)| {
                let s = f.scene.borrow();
                f.anims
                    .borrow_mut()
                    .crossfade(&s, EntityId(id as u64), &clip, duration);
                Ok(())
            },
        )?,
    )?;
    engine.set(
        "anim_set_time",
        slot.function(lua, move |_, f, (id, t): (f64, f32)| {
            let s = f.scene.borrow();
            if let Some(head) = f.anims.borrow_mut().head(&s, EntityId(id as u64)) {
                head.time = t.max(0.0);
                // Where its pose already is: nothing to apply again.
                head.dirty |= head.posed != Some(head.time);
            }
            Ok(())
        })?,
    )?;
    Ok(())
}

/// Physics for scripts: queries (`Physics`), rigid bodies (`self.rigidbody`) and character
/// controllers (`self.character`).
fn register_physics(lua: &Lua, engine: &Table, slot: &FrameSlot) -> mlua::Result<()> {
    engine.set(
        "physics_raycast",
        slot.function(
            lua,
            move |lua,
                  f,
                  (o, d, max, mask, triggers, all): (
                Value,
                Value,
                Option<f32>,
                Option<f64>,
                Option<bool>,
                Option<bool>,
            )| {
                let o = need_vec(&o, "Physics.raycast's origin")?;
                let d = need_vec(&d, "Physics.raycast's direction")?;
                let s = f.scene.borrow();
                f.physics.borrow_mut().ready_queries(&s);
                let p = f.physics.borrow();
                let max = max.unwrap_or(f32::MAX);
                let triggers = triggers.unwrap_or(false);
                if all.unwrap_or(false) {
                    let list = lua.create_table()?;
                    for (i, h) in p
                        .raycast_all(o, d, max, mask_of(mask), triggers)
                        .iter()
                        .enumerate()
                    {
                        list.set(i + 1, hit_table(lua, &s, h)?)?;
                    }
                    return Ok(Value::Table(list));
                }
                match p.raycast(o, d, max, mask_of(mask), triggers) {
                    Some(h) => hit_table(lua, &s, &h),
                    None => Ok(Value::Nil),
                }
            },
        )?,
    )?;
    engine.set(
        "physics_raycast_batch",
        slot.function(
            lua,
            move |lua,
                  f,
                  (origins, dirs, max, mask, triggers): (
                Table,
                Table,
                Option<f32>,
                Option<f64>,
                Option<bool>,
            )| {
                let n = origins.raw_len();
                if dirs.raw_len() != n {
                    return Err(mlua::Error::runtime(format!(
                        "Physics.raycast_batch: {n} origins but {} directions (one each)",
                        dirs.raw_len()
                    )));
                }
                let max = max.unwrap_or(f32::MAX);
                let mut rays = Vec::with_capacity(n);
                for i in 1..=n {
                    let o = need_vec(&origins.raw_get(i)?, "Physics.raycast_batch's origins")?;
                    let d = need_vec(&dirs.raw_get(i)?, "Physics.raycast_batch's directions")?;
                    rays.push((o, d, max));
                }
                let s = f.scene.borrow();
                f.physics.borrow_mut().ready_queries(&s);
                let hits = f.physics.borrow().raycast_many(
                    &rays,
                    mask_of(mask),
                    triggers.unwrap_or(false),
                );
                let list = lua.create_table_with_capacity(n, 0)?;
                for (i, h) in hits.iter().enumerate() {
                    let v = match h {
                        Some(h) => hit_table(lua, &s, h)?,
                        None => Value::Boolean(false),
                    };
                    list.raw_set(i + 1, v)?;
                }
                Ok(list)
            },
        )?,
    )?;
    engine.set(
        "physics_spherecast",
        slot.function(
            lua,
            move |lua,
                  f,
                  (o, r, d, max, mask, triggers): (
                Value,
                f32,
                Value,
                Option<f32>,
                Option<f64>,
                Option<bool>,
            )| {
                let o = need_vec(&o, "Physics.spherecast's origin")?;
                let d = need_vec(&d, "Physics.spherecast's direction")?;
                let s = f.scene.borrow();
                f.physics.borrow_mut().ready_queries(&s);
                let p = f.physics.borrow();
                match p.spherecast(
                    o,
                    r,
                    d,
                    max.unwrap_or(f32::MAX),
                    mask_of(mask),
                    triggers.unwrap_or(false),
                ) {
                    Some(h) => hit_table(lua, &s, &h),
                    None => Ok(Value::Nil),
                }
            },
        )?,
    )?;
    // Casts, checks and overlaps of any shape: a sphere (`a` its radius), a box (`a` its half
    // size, `b` its rotation) or a capsule (`p` and `a` its ends, `b` its radius).
    engine.set(
        "physics_shape",
        slot.function(
            lua,
            move |lua, f, (op, kind, p, a, b, dir, max, mask, triggers): ShapeQuery| {
                use umbara_physics::QueryShape;
                let what = format!("Physics's {kind}");
                let p = need_vec(&p, &what)?;
                let (shape, rot) = match kind.as_str() {
                    "sphere" => (QueryShape::Sphere(number_of(&a, &what)?), Quat::IDENTITY),
                    "box" => (QueryShape::Box(need_vec(&a, &what)?), rotation_of(&b)?),
                    _ => {
                        let r = number_of(b.as_ref().unwrap_or(&Value::Nil), &what)?;
                        (
                            QueryShape::Capsule(p, need_vec(&a, &what)?, r),
                            Quat::IDENTITY,
                        )
                    }
                };
                let (mask, triggers) = (mask_of(mask), triggers.unwrap_or(false));
                let s = f.scene.borrow();
                f.physics.borrow_mut().ready_queries(&s);
                let ph = f.physics.borrow();
                match op.as_str() {
                    "cast" => {
                        let d = need_vec(dir.as_ref().unwrap_or(&Value::Nil), &what)?;
                        let max = max.unwrap_or(f32::MAX);
                        match ph.cast(shape, p, rot, d, max, mask, triggers) {
                            Some(h) => hit_table(lua, &s, &h),
                            None => Ok(Value::Nil),
                        }
                    }
                    "check" => Ok(Value::Boolean(ph.check(shape, p, rot, mask, triggers))),
                    _ => {
                        let found = ph.overlap_shape(shape, p, rot, mask, triggers);
                        let ids: Vec<f64> = found.into_iter().map(|e| s.id(e).0 as f64).collect();
                        Ok(Value::Table(lua.create_sequence_from(ids)?))
                    }
                }
            },
        )?,
    )?;
    // A spline (`self.spline`): its length, places along it, the nearest to a point.
    engine.set(
        "spline_query",
        slot.function(lua, move |lua, f, (id, what, arg): (f64, String, Value)| {
            use umbara_scene::spline::Spline;
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(mlua::MultiValue::new());
            };
            let Some(spline) = s.get::<Spline>(e) else {
                return Ok(mlua::MultiValue::new());
            };
            let m = s.global_matrix(e);
            let sampled = spline.sampled();
            let v = |v: glam::Vec3| Value::Vector(mlua::Vector::new(v.x, v.y, v.z));
            let dir = |d: glam::Vec3| v(m.transform_vector3(d).normalize_or_zero());
            match what.as_str() {
                "length" => Ok(mlua::MultiValue::from_iter([Value::Number(f64::from(
                    sampled.length,
                ))])),
                "at" => {
                    let d = match arg {
                        Value::Number(n) => n as f32,
                        Value::Integer(n) => n as f32,
                        _ => 0.0,
                    };
                    let f = sampled.frame(d);
                    let t = lua.create_table()?;
                    t.set("position", v(m.transform_point3(f.position)))?;
                    t.set("forward", dir(f.forward))?;
                    t.set("right", dir(f.right))?;
                    t.set("up", dir(f.up))?;
                    t.set("width", f.width)?;
                    t.set("distance", f.distance)?;
                    Ok(mlua::MultiValue::from_iter([Value::Table(t)]))
                }
                "nearest" => {
                    let p = need_vec(&arg, "spline:nearest's point")?;
                    let local = m.inverse().transform_point3(p);
                    let (d, at) = sampled.nearest(local);
                    Ok(mlua::MultiValue::from_iter([
                        Value::Number(f64::from(d)),
                        v(m.transform_point3(at)),
                    ]))
                }
                other => Err(mlua::Error::runtime(format!("a spline has no \"{other}\""))),
            }
        })?,
    )?;
    // A wheel's state (`self.wheel`), and its pose for its mesh.
    engine.set(
        "wheel_get",
        slot.function(lua, move |lua, f, (id, key): (f64, String)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(mlua::MultiValue::new());
            };
            let p = f.physics.borrow();
            let one = |v: Value| Ok(mlua::MultiValue::from_iter([v]));
            // Not a wheel of a body yet (made this frame, its body's next step makes it): off
            // the ground, still.
            let Some(w) = p.wheel_state(e) else {
                return match key.as_str() {
                    "is_grounded" => one(Value::Boolean(false)),
                    "rpm" | "compression" => one(Value::Number(0.0)),
                    "hit" => one(Value::Nil),
                    _ => {
                        let m = s.global_matrix(e);
                        let (_, r, t) = m.to_scale_rotation_translation();
                        Ok(mlua::MultiValue::from_iter([
                            to_lua_vec(t),
                            Value::UserData(lua.create_userdata(LuaQuat(r))?),
                        ]))
                    }
                };
            };
            match key.as_str() {
                "is_grounded" => one(Value::Boolean(w.grounded)),
                "rpm" => one(Value::Number(f64::from(w.rpm))),
                "compression" => one(Value::Number(f64::from(w.compression))),
                "hit" => {
                    if !w.grounded {
                        return one(Value::Nil);
                    }
                    let t = lua.create_table()?;
                    t.set("point", to_lua_vec(w.point))?;
                    t.set("normal", to_lua_vec(w.normal))?;
                    t.set("id", w.ground.map(|g| s.id(g).0 as f64))?;
                    t.set("force", f64::from(w.load))?;
                    t.set("forward_slip", f64::from(w.forward_slip))?;
                    t.set("sideways_slip", f64::from(w.sideways_slip))?;
                    t.set("forward_dir", to_lua_vec(w.forward))?;
                    t.set("sideways_dir", to_lua_vec(w.sideways))?;
                    one(Value::Table(t))
                }
                _ => Ok(mlua::MultiValue::from_iter([
                    to_lua_vec(w.position),
                    Value::UserData(lua.create_userdata(LuaQuat(w.rotation))?),
                ])),
            }
        })?,
    )?;
    engine.set(
        "physics_ignore",
        slot.function(
            lua,
            move |_, f, (a, b, ignore): (f64, f64, Option<bool>)| {
                let s = f.scene.borrow();
                let (Some(a), Some(b)) = (entity_of(&s, a), entity_of(&s, b)) else {
                    return Ok(false);
                };
                let mut p = f.physics.borrow_mut();
                if let Some(on) = ignore {
                    p.ignore_collision(a, b, on);
                }
                Ok(p.is_ignoring(a, b))
            },
        )?,
    )?;
    engine.set(
        "physics_joint",
        slot.function(lua, move |_, f, id: f64| {
            let s = f.scene.borrow();
            let p = f.physics.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok((None, 0.0, 0.0));
            };
            let (force, torque) = p.joint_force(e).unwrap_or_default();
            Ok((p.joint_position(e), force, torque))
        })?,
    )?;
    engine.set(
        "physics_layers",
        slot.function(
            lua,
            move |_, f, (a, b, collide): (f64, f64, Option<bool>)| {
                let (a, b) = (a.clamp(0.0, 31.0) as u8, b.clamp(0.0, 31.0) as u8);
                let mut p = f.physics.borrow_mut();
                if let Some(on) = collide {
                    p.set_layers_collide(a, b, on);
                }
                Ok(p.settings().collides(a, b))
            },
        )?,
    )?;
    engine.set(
        "physics_overlap",
        slot.function(
            lua,
            move |_,
                  f,
                  (kind, c, size, rot, mask, triggers): (
                String,
                Value,
                Value,
                Option<Value>,
                Option<f64>,
                Option<bool>,
            )| {
                let c = need_vec(&c, "the overlap's centre")?;
                let s = f.scene.borrow();
                f.physics.borrow_mut().ready_queries(&s);
                let p = f.physics.borrow();
                let triggers = triggers.unwrap_or(false);
                let found = if kind == "sphere" {
                    let r = match size {
                        Value::Number(n) => n as f32,
                        Value::Integer(n) => n as f32,
                        _ => {
                            return Err(mlua::Error::runtime(
                                "Physics.overlap_sphere needs a radius",
                            ));
                        }
                    };
                    p.overlap_sphere(c, r, mask_of(mask), triggers)
                } else {
                    let half = need_vec(&size, "Physics.overlap_box's half size")?;
                    let r = rot
                        .as_ref()
                        .and_then(vec3)
                        .map_or(Quat::IDENTITY, from_euler_degrees);
                    p.overlap_box(c, half, r, mask_of(mask), triggers)
                };
                Ok(found
                    .into_iter()
                    .map(|e| s.id(e).0 as f64)
                    .collect::<Vec<f64>>())
            },
        )?,
    )?;
    engine.set(
        "physics_gravity",
        slot.function(lua, move |_, f, v: Option<Value>| {
            let mut p = f.physics.borrow_mut();
            if let Some(v) = v
                && let Some(g) = finite(f, need_vec(&v, "Physics.gravity")?, "Physics.gravity")
            {
                p.set_gravity(g);
            }
            Ok(to_lua_vec(p.gravity()))
        })?,
    )?;
    engine.set(
        "rb_get",
        slot.function(lua, move |_, f, (id, key): (f64, String)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(Value::Nil);
            };
            // Made this frame (the scene's first, instantiated, its component added): into
            // the world now, as setting does, so its mass and inertia read as they are (before,
            // they read 0 in a script's start).
            if !f.physics.borrow().has_body(e) && s.has::<umbara_scene::components::RigidBody>(e) {
                f.physics.borrow_mut().sync(&s);
            }
            let p = f.physics.borrow();
            Ok(match key.as_str() {
                "velocity" => to_lua_vec(p.velocity(e)),
                "angular_velocity" => to_lua_vec(p.angular_velocity(e)),
                "mass" => Value::Number(f64::from(p.mass(e))),
                "center_of_mass" => to_lua_vec(p.local_center_of_mass(e)),
                // Where the entity is as the scene has it: drawn (between two steps) in an
                // update, the physics' own in a physics_update. A camera following it in
                // post_update follows what's drawn (from the physics' pose, the body shook
                // on screen at more frames a second than steps).
                // Before its first step (no body yet): the entity's position.
                "world_center_of_mass" => {
                    let (_, r, t) = s.global_matrix(e).to_scale_rotation_translation();
                    if p.has_body(e) {
                        to_lua_vec(t + r * p.local_center_of_mass(e))
                    } else {
                        to_lua_vec(t)
                    }
                }
                "inertia" => to_lua_vec(p.inertia(e)),
                "is_sleeping" => Value::Boolean(p.is_sleeping(e)),
                "exists" => Value::Boolean(p.has_body(e)),
                _ => Value::Nil,
            })
        })?,
    )?;
    engine.set(
        "rb_set",
        slot.function(lua,move |_, f, (id, key, v): (f64, String, Value)| {
            // Its mass: on its Rigid Body, and in the world at once.
            if key == "mass" {
                let m = match v {
                    Value::Number(n) => n,
                    Value::Integer(n) => n as f64,
                    _ => {
                        return Err(mlua::Error::runtime(
                            "rigidbody.mass needs a number (kilograms)",
                        ));
                    }
                };
                if !(m.is_finite() && m > 0.0) {
                    return Err(mlua::Error::runtime(format!(
                        "rigidbody.mass must be more than 0 (not {m})"
                    )));
                }
                let mut s = f.scene.borrow_mut();
                let Some(e) = entity_of(&s, id) else {
                    return Ok(());
                };
                let Some(mut rb) = s.get::<umbara_scene::components::RigidBody>(e) else {
                    return Ok(());
                };
                rb.mass = m as f32;
                s.insert(e, rb);
                f.physics.borrow_mut().sync(&s);
                return Ok(());
            }
            let what = format!("rigidbody.{key}");
            let Some(v) = finite(f, need_vec(&v, &what)?, &what) else {
                return Ok(());
            };
            // Its own centre of mass or inertia: on its Rigid Body, and in the world at once.
            if key == "center_of_mass" || key == "inertia" {
                let mut s = f.scene.borrow_mut();
                let Some(e) = entity_of(&s, id) else {
                    return Ok(());
                };
                let Some(mut rb) = s.get::<umbara_scene::components::RigidBody>(e) else {
                    return Ok(());
                };
                if key == "center_of_mass" {
                    rb.auto_center_of_mass = false;
                    rb.center_of_mass = v;
                } else {
                    rb.auto_inertia = false;
                    rb.inertia = v;
                }
                s.insert(e, rb);
                f.physics.borrow_mut().sync(&s);
                return Ok(());
            }
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(());
            };
            let mut p = f.physics.borrow_mut();
            // Made this frame (instantiated, or its component added): into the world now.
            if !p.has_body(e) {
                p.sync(&s);
            }
            match key.as_str() {
                "velocity" => p.set_velocity(e, v),
                "angular_velocity" => p.set_angular_velocity(e, v),
                other => {
                    return Err(mlua::Error::runtime(format!(
                        "rigidbody.{other} can't be set (velocity, angular_velocity, mass,                          center_of_mass, inertia)"
                    )));
                }
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "rb_force",
        slot.function(lua,move |_, f, (id, kind, v, at, mode): (f64, String, Value, Option<Value>, Option<String>)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(());
            };
            let what = format!("rigidbody:{kind}");
            let Some(v) = finite(f, need_vec(&v, &what)?, &what) else {
                return Ok(());
            };
            let at = match at.as_ref().and_then(vec3) {
                Some(p) => match finite(f, p, &what) {
                    Some(p) => Some(p),
                    None => return Ok(()),
                },
                None => None,
            };
            let mode = force_mode(mode.as_deref().unwrap_or("force"))?;
            let mut p = f.physics.borrow_mut();
            if !p.has_body(e) {
                p.sync(&s);
            }
            match (kind.as_str(), at) {
                ("add_torque", _) => p.add_torque(e, v, mode),
                (_, Some(point)) => p.add_force_at(e, v, point, mode),
                _ => p.add_force(e, v, mode),
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "rb_move",
        slot.function(
            lua,
            move |_, f, (id, pos, rot): (f64, Option<Value>, Option<Value>)| {
                let s = f.scene.borrow();
                let Some(e) = entity_of(&s, id) else {
                    return Ok(());
                };
                let mut physics = f.physics.borrow_mut();
                // Made this frame: into the world first.
                if !physics.has_body(e) {
                    physics.sync(&s);
                }
                let p = pos
                    .as_ref()
                    .and_then(vec3)
                    .and_then(|v| finite(f, v, "rigidbody:move_position"));
                let r = rot
                    .as_ref()
                    .and_then(vec3)
                    .and_then(|v| finite(f, v, "rigidbody:move_rotation"))
                    .map(from_euler_degrees);
                physics.move_to(e, p, r);
                Ok(())
            },
        )?,
    )?;
    engine.set(
        "rb_sleep",
        slot.function(lua, move |_, f, (id, sleep): (f64, bool)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(());
            };
            let mut p = f.physics.borrow_mut();
            if sleep {
                p.sleep(e);
            } else {
                p.wake_up(e);
            }
            Ok(())
        })?,
    )?;
    engine.set(
        "character_move",
        slot.function(lua, move |lua, f, (id, motion): (f64, Value)| {
            // Not finite: it stays where it is (and its result reads as such).
            let motion = finite(f, need_vec(&motion, "character:move")?, "character:move")
                .unwrap_or(Vec3::ZERO);
            let mut s = f.scene.borrow_mut();
            let Some(e) = entity_of(&s, id) else {
                return Ok(Value::Nil);
            };
            let m = f
                .physics
                .borrow_mut()
                .move_character(&mut s, e, motion, f.dt.get());
            let t = lua.create_table()?;
            t.set("grounded", m.grounded)?;
            t.set("moved", to_lua_vec(m.moved))?;
            t.set("below", m.below)?;
            t.set("above", m.above)?;
            t.set("sides", m.sides)?;
            let hits = lua.create_table()?;
            for h in &m.hits {
                hits.push(hit_table(lua, &s, h)?)?;
            }
            t.set("hits", hits)?;
            Ok(Value::Table(t))
        })?,
    )?;
    engine.set(
        "character_get",
        slot.function(lua, move |lua, f, (id, key): (f64, String)| {
            let s = f.scene.borrow();
            let Some(e) = entity_of(&s, id) else {
                return Ok(Value::Nil);
            };
            let p = f.physics.borrow();
            Ok(match key.as_str() {
                "is_grounded" => Value::Boolean(p.is_grounded(e)),
                "collision_flags" => {
                    let [below, above, sides] = p.character_flags(e);
                    let t = lua.create_table()?;
                    t.set("below", below)?;
                    t.set("above", above)?;
                    t.set("sides", sides)?;
                    Value::Table(t)
                }
                "velocity" => to_lua_vec(p.velocity(e)),
                _ => Value::Nil,
            })
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod name_tests {
    use super::{component_named, same_name};

    /// Scripts name components with or without spaces, in any case; nothing else matches.
    #[test]
    fn components_are_found_by_name_whatever_the_spaces_and_case() {
        assert!(same_name("UI Text", "uitext"));
        assert!(same_name("UI Text", " ui  TEXT "));
        assert!(same_name("", "  "));
        assert!(!same_name("UI Text", "UI Texts"));
        assert!(!same_name("UI Text", "UI Tex"));
        assert!(!same_name("Light", "Lights"));
        for name in ["UI Text", "uitext", "MeshRenderer", "mesh renderer"] {
            assert!(component_named(name).is_some(), "{name}");
        }
        // By the type's name too, where the shown one isn't it.
        assert_eq!(component_named("Text3D").map(|c| c.name), Some("3D Text"));
        assert_eq!(component_named("3D Text").map(|c| c.name), Some("3D Text"));
        assert_eq!(component_named("ui text").map(|c| c.name), Some("UI Text"));
        assert!(
            component_named("Script").is_none(),
            "scripts aren't asked for so"
        );
        assert!(component_named("Nothing Like It").is_none());
    }
}
