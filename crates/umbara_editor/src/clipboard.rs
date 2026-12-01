//! The Inspector's Copy and Paste of values: copied from any field (a component's, a
//! script's, a material's) and pasted into any of a kind that takes it. A colour from a light
//! goes into a script's colour field or a material's; a number, a vector, a gradient, a curve
//! the same. What has no common kind (an enum, an asset) pastes only into the same type.
//!
//! Copied values also go to the system's clipboard as text: a colour as `#RRGGBBAA`.

use std::cell::RefCell;

use bevy_reflect::{PartialReflect, Reflect};
use egui::Ui;
use umbara_assets::shader::PropertyValue;
use umbara_scene::components::{Color, Rgba, ScriptValue};
use umbara_scene::curves::{Curve, Gradient};

/// A value copied.
#[derive(Debug)]
pub enum Copied {
    Number(f64),
    Bool(bool),
    Text(String),
    Vector([f32; 4]),
    /// sRGB, and its opacity if it has one (pasted where there's none, the field keeps its
    /// own).
    Color([f32; 3], Option<f32>),
    Gradient(Gradient),
    Curve(Curve),
    /// Anything else: pasted only into a field of the same type.
    Other(Box<dyn Reflect>),
    /// A script's entity, asset or list: into another script field of the same kind.
    Script(ScriptValue),
}

thread_local! {
    static CLIPBOARD: RefCell<Option<Copied>> = const { RefCell::new(None) };
}

fn set(ui: &Ui, c: Copied) {
    ui.ctx().copy_text(text(&c));
    CLIPBOARD.with(|b| *b.borrow_mut() = Some(c));
}

fn with<R>(f: impl FnOnce(Option<&Copied>) -> R) -> R {
    CLIPBOARD.with(|b| f(b.borrow().as_ref()))
}

/// How a value reads as text (for other programs).
fn text(c: &Copied) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    match c {
        Copied::Number(n) => format!("{n}"),
        Copied::Bool(b) => format!("{b}"),
        Copied::Text(s) => s.clone(),
        Copied::Vector(v) => format!("{}, {}, {}", v[0], v[1], v[2]),
        Copied::Color(c, a) => format!(
            "#{:02X}{:02X}{:02X}{:02X}",
            byte(c[0]),
            byte(c[1]),
            byte(c[2]),
            byte(a.unwrap_or(1.0))
        ),
        Copied::Gradient(g) => format!("{g:?}"),
        Copied::Curve(c) => format!("{c:?}"),
        Copied::Other(v) => format!("{:?}", v.as_partial_reflect()),
        Copied::Script(v) => format!("{v:?}"),
    }
}

// ---- A component's (or settings') field, by reflection. ----

/// What `field` is as a copied value.
fn of_reflect(field: &dyn PartialReflect) -> Option<Copied> {
    if let Some(v) = field.try_downcast_ref::<f32>() {
        return Some(Copied::Number(f64::from(*v)));
    }
    if let Some(v) = field.try_downcast_ref::<f64>() {
        return Some(Copied::Number(*v));
    }
    if let Some(v) = field.try_downcast_ref::<i32>() {
        return Some(Copied::Number(f64::from(*v)));
    }
    if let Some(v) = field.try_downcast_ref::<u32>() {
        return Some(Copied::Number(f64::from(*v)));
    }
    if let Some(v) = field.try_downcast_ref::<bool>() {
        return Some(Copied::Bool(*v));
    }
    if let Some(v) = field.try_downcast_ref::<String>() {
        return Some(Copied::Text(v.clone()));
    }
    if let Some(v) = field.try_downcast_ref::<glam::Vec3>() {
        return Some(Copied::Vector([v.x, v.y, v.z, 0.0]));
    }
    if let Some(v) = field.try_downcast_ref::<glam::Vec2>() {
        return Some(Copied::Vector([v.x, v.y, 0.0, 0.0]));
    }
    if let Some(c) = field.try_downcast_ref::<Color>() {
        return Some(Copied::Color([c.r, c.g, c.b], None));
    }
    if let Some(c) = field.try_downcast_ref::<Rgba>() {
        return Some(Copied::Color([c.r, c.g, c.b], Some(c.a)));
    }
    if let Some(g) = field.try_downcast_ref::<Gradient>() {
        return Some(Copied::Gradient(g.clone()));
    }
    if let Some(c) = field.try_downcast_ref::<Curve>() {
        return Some(Copied::Curve(c.clone()));
    }
    field.reflect_clone().ok().map(Copied::Other)
}

/// Copies `field`.
pub fn copy_reflect(ui: &Ui, field: &dyn PartialReflect) {
    if let Some(c) = of_reflect(field) {
        set(ui, c);
    }
}

/// Puts `c` into `field` (or, with `field` none, says whether it would fit).
fn into_reflect(c: &Copied, field: &mut dyn PartialReflect, write: bool) -> bool {
    macro_rules! put {
        ($t:ty, $v:expr) => {
            if let Some(f) = field.try_downcast_mut::<$t>() {
                if write {
                    *f = $v;
                }
                return true;
            }
        };
    }
    match c {
        Copied::Number(n) => {
            put!(f32, *n as f32);
            put!(f64, *n);
            put!(i32, n.round() as i32);
            put!(u32, n.round().max(0.0) as u32);
        }
        Copied::Bool(b) => put!(bool, *b),
        Copied::Text(s) => put!(String, s.clone()),
        Copied::Vector(v) => {
            put!(glam::Vec3, glam::Vec3::new(v[0], v[1], v[2]));
            put!(glam::Vec2, glam::Vec2::new(v[0], v[1]));
        }
        Copied::Color(rgb, a) => {
            put!(Color, Color::rgb(rgb[0], rgb[1], rgb[2]));
            if let Some(f) = field.try_downcast_mut::<Rgba>() {
                if write {
                    *f = Rgba::new(rgb[0], rgb[1], rgb[2], a.unwrap_or(f.a));
                }
                return true;
            }
        }
        Copied::Gradient(g) => put!(Gradient, g.clone()),
        Copied::Curve(cv) => put!(Curve, cv.clone()),
        Copied::Other(v) => {
            if v.reflect_type_path() == field.reflect_type_path() {
                return !write || field.try_apply(v.as_partial_reflect()).is_ok();
            }
        }
        Copied::Script(_) => {}
    }
    false
}

/// Whether what's copied fits `field`.
pub fn can_paste_reflect(field: &dyn PartialReflect) -> bool {
    // (Checked on a copy: nothing is written.)
    let Ok(mut probe) = field.reflect_clone() else {
        return false;
    };
    with(|c| c.is_some_and(|c| into_reflect(c, probe.as_partial_reflect_mut(), false)))
}

/// Pastes into `field`; whether it fit.
pub fn paste_reflect(field: &mut dyn PartialReflect) -> bool {
    with(|c| c.is_some_and(|c| into_reflect(c, field, true)))
}

// ---- A script's field. ----

pub fn copy_script(ui: &Ui, v: &ScriptValue) {
    let c = match v {
        ScriptValue::Number(n) => Copied::Number(*n),
        ScriptValue::Bool(b) => Copied::Bool(*b),
        ScriptValue::Text(s) => Copied::Text(s.clone()),
        ScriptValue::Vector(v) => Copied::Vector([v.x, v.y, v.z, 0.0]),
        ScriptValue::Color(c) => Copied::Color([c.r, c.g, c.b], None),
        ScriptValue::Curve(c) => Copied::Curve(c.clone()),
        ScriptValue::Gradient(g) => Copied::Gradient(g.clone()),
        // An entity, an asset, a list: as it is (for another field like it).
        other => Copied::Script(other.clone()),
    };
    set(ui, c);
}

fn into_script(c: &Copied, v: &mut ScriptValue, write: bool) -> bool {
    let new = match (c, &*v) {
        (Copied::Number(n), ScriptValue::Number(_)) => ScriptValue::Number(*n),
        (Copied::Bool(b), ScriptValue::Bool(_)) => ScriptValue::Bool(*b),
        (Copied::Text(s), ScriptValue::Text(_)) => ScriptValue::Text(s.clone()),
        (Copied::Vector(x), ScriptValue::Vector(_)) => {
            ScriptValue::Vector(glam::Vec3::new(x[0], x[1], x[2]))
        }
        (Copied::Color(rgb, _), ScriptValue::Color(_)) => {
            ScriptValue::Color(Color::rgb(rgb[0], rgb[1], rgb[2]))
        }
        (Copied::Curve(cv), ScriptValue::Curve(_)) => ScriptValue::Curve(cv.clone()),
        (Copied::Gradient(g), ScriptValue::Gradient(_)) => ScriptValue::Gradient(g.clone()),
        (Copied::Script(s), _) if std::mem::discriminant(s) == std::mem::discriminant(&*v) => {
            s.clone()
        }
        _ => return false,
    };
    if write {
        *v = new;
    }
    true
}

pub fn can_paste_script(v: &ScriptValue) -> bool {
    let mut probe = v.clone();
    with(|c| c.is_some_and(|c| into_script(c, &mut probe, false)))
}

pub fn paste_script(v: &mut ScriptValue) -> bool {
    with(|c| c.is_some_and(|c| into_script(c, v, true)))
}

// ---- A material's property. ----

pub fn copy_property(ui: &Ui, v: &PropertyValue) {
    let c = match v {
        PropertyValue::Float(f) => Copied::Number(f64::from(*f)),
        PropertyValue::Int(i) => Copied::Number(f64::from(*i)),
        PropertyValue::Bool(b) => Copied::Bool(*b),
        PropertyValue::Choice(s) | PropertyValue::Texture(s) => Copied::Text(s.clone()),
        PropertyValue::Color(c) => Copied::Color([c[0], c[1], c[2]], Some(c[3])),
        PropertyValue::Vector(v) => Copied::Vector(*v),
    };
    set(ui, c);
}

fn into_property(c: &Copied, v: &mut PropertyValue, write: bool) -> bool {
    let new = match (c, &*v) {
        (Copied::Number(n), PropertyValue::Float(_)) => PropertyValue::Float(*n as f32),
        (Copied::Number(n), PropertyValue::Int(_)) => PropertyValue::Int(n.round() as i32),
        (Copied::Bool(b), PropertyValue::Bool(_)) => PropertyValue::Bool(*b),
        (Copied::Color(rgb, a), PropertyValue::Color(old)) => {
            PropertyValue::Color([rgb[0], rgb[1], rgb[2], a.unwrap_or(old[3])])
        }
        (Copied::Vector(x), PropertyValue::Vector(_)) => PropertyValue::Vector(*x),
        // A texture's reference, from another texture property.
        (Copied::Text(s), PropertyValue::Texture(_)) => PropertyValue::Texture(s.clone()),
        _ => return false,
    };
    if write {
        *v = new;
    }
    true
}

pub fn can_paste_property(v: &PropertyValue) -> bool {
    let mut probe = v.clone();
    with(|c| c.is_some_and(|c| into_property(c, &mut probe, false)))
}

pub fn paste_property(v: &mut PropertyValue) -> bool {
    with(|c| c.is_some_and(|c| into_property(c, v, true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(c: Copied) {
        CLIPBOARD.with(|b| *b.borrow_mut() = Some(c));
    }

    /// A colour copied from one kind of field pastes into the others: a component's (with
    /// or without opacity), a script's, a material's; the opacity stays where none was
    /// copied. A number doesn't go into a colour.
    #[test]
    fn colours_paste_across_kinds_of_field() {
        let light = Color::rgb(1.0, 0.5, 0.25);
        let Some(c) = of_reflect(&light) else {
            unreachable!("a colour copies");
        };
        assert_eq!(text(&c), "#FF8040FF");
        copy(c);
        let mut tint = Rgba::new(0.0, 0.0, 0.0, 0.3);
        assert!(can_paste_reflect(&tint) && paste_reflect(&mut tint));
        assert_eq!(tint, Rgba::new(1.0, 0.5, 0.25, 0.3));
        let mut field = ScriptValue::Color(Color::rgb(0.0, 0.0, 0.0));
        assert!(paste_script(&mut field));
        assert_eq!(field, ScriptValue::Color(light));
        let mut prop = PropertyValue::Color([0.0, 0.0, 0.0, 0.6]);
        assert!(paste_property(&mut prop));
        assert_eq!(prop, PropertyValue::Color([1.0, 0.5, 0.25, 0.6]));
        // With its opacity, from a material: into an interface colour, all of it.
        copy(Copied::Color([0.2, 0.4, 0.6], Some(0.5)));
        assert!(paste_reflect(&mut tint));
        assert_eq!(tint, Rgba::new(0.2, 0.4, 0.6, 0.5));
        copy(Copied::Number(3.0));
        assert!(!can_paste_reflect(&tint) && !paste_reflect(&mut tint));
        let mut size = 1.0f32;
        assert!(paste_reflect(&mut size));
        assert_eq!(size, 3.0);
        assert!(!paste_script(&mut field));
    }

    /// Gradients, curves and what has no common kind (an enum) paste where they fit.
    #[test]
    fn gradients_and_the_rest_paste_where_they_fit() {
        let g = Gradient::default();
        let Some(c) = of_reflect(&g) else {
            unreachable!();
        };
        copy(c);
        let mut field = ScriptValue::Gradient(Gradient { keys: Vec::new() });
        assert!(paste_script(&mut field));
        assert_eq!(field, ScriptValue::Gradient(g));
        let mode = umbara_scene::components::LightKind::Spot;
        let Some(c) = of_reflect(&mode) else {
            unreachable!();
        };
        copy(c);
        let mut other = umbara_scene::components::LightKind::Point;
        assert!(paste_reflect(&mut other));
        assert_eq!(other, umbara_scene::components::LightKind::Spot);
        let mut number = 0.0f32;
        assert!(!paste_reflect(&mut number));
        // A script's entity field into another entity field only.
        let mut a = ScriptValue::Entity(None);
        let b = ScriptValue::Entity(Some(umbara_scene::components::EntityId(7)));
        copy(Copied::Script(b.clone()));
        assert!(paste_script(&mut a));
        assert_eq!(a, b);
        assert!(!paste_script(&mut ScriptValue::Number(1.0)));
    }
}
