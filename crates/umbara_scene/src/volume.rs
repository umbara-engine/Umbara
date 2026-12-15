//! Post-processing volumes: which profiles reach a camera, and how much, and how they blend.
//!
//! The graphics settings' default profile is the base. Over it, every enabled [`Volume`] on an
//! active entity in the camera's volume mask blends in, the lower priority first: a global one
//! by its weight, a local one by its weight where the camera is inside its shape, fading over
//! its blend distance outside it. Only the effects a profile turns on take part: a profile with
//! just a vignette leaves the rest of the image as the volumes below made it.

use bevy_reflect::{PartialReflect, ReflectMut, ReflectRef};
use glam::{Mat4, Vec3};

use crate::components::{PostProfile, PostProfileRef, Volume, VolumeMode, VolumeShape};
use crate::{Entity, Scene};

/// What kind of value an effect's setting takes, for scripts.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingKind {
    Number,
    Boolean,
    /// A colour (`Color()`) or a vector.
    Vector,
    /// One of these names.
    Choice(Vec<String>),
}

/// Every effect a profile has (by its field's name, `bloom`) and the settings scripts can
/// set on it (numbers, toggles, colours and vectors, choices; not curves), in order.
pub fn post_settings() -> Vec<(String, Vec<(String, SettingKind)>)> {
    let profile = PostProfile::default();
    let ReflectRef::Struct(p) = profile.reflect_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in 0..p.field_len() {
        let (Some(name), Some(effect)) = (p.name_at(i), p.field_at(i)) else {
            continue;
        };
        let ReflectRef::Struct(e) = effect.reflect_ref() else {
            continue;
        };
        let mut fields = Vec::new();
        for j in 0..e.field_len() {
            let (Some(field), Some(value)) = (e.name_at(j), e.field_at(j)) else {
                continue;
            };
            if let Some(kind) = setting_kind(value) {
                fields.push((field.to_owned(), kind));
            }
        }
        if !fields.is_empty() {
            out.push((name.to_owned(), fields));
        }
    }
    out
}

fn setting_kind(v: &dyn PartialReflect) -> Option<SettingKind> {
    use crate::components::Color;
    if v.try_downcast_ref::<f32>().is_some()
        || v.try_downcast_ref::<u32>().is_some()
        || v.try_downcast_ref::<i32>().is_some()
    {
        return Some(SettingKind::Number);
    }
    if v.try_downcast_ref::<bool>().is_some() {
        return Some(SettingKind::Boolean);
    }
    if v.try_downcast_ref::<Color>().is_some() || v.try_downcast_ref::<Vec3>().is_some() {
        return Some(SettingKind::Vector);
    }
    let info = v.get_represented_type_info()?;
    let bevy_reflect::TypeInfo::Enum(e) = info else {
        return None;
    };
    let names: Vec<String> = e
        .iter()
        .filter(|v| matches!(v, bevy_reflect::enums::VariantInfo::Unit(_)))
        .map(|v| v.name().to_owned())
        .collect();
    (names.len() == e.variant_len()).then_some(SettingKind::Choice(names))
}

/// What scripts set on a volume (`Volume::overrides`) applied to its profile `p`, in order.
/// An effect's `enabled` turns it on or off in the profile (off, the volume fades it out of
/// what's under it). A path that isn't a setting, or a value of another kind, is left out.
pub fn apply_overrides(p: &mut PostProfile, overrides: &[crate::settings::PostOverride]) {
    use crate::settings::PostValue;
    use bevy_reflect::GetPath;
    for o in overrides {
        if let (Some(effect), PostValue::Bool(on)) = (o.path.strip_suffix(".enabled"), &o.value) {
            if p.reflect_path(o.path.as_str()).is_ok() {
                p.set_effect(effect, *on);
            }
            continue;
        }
        let Ok(f) = p.reflect_path_mut(o.path.as_str()) else {
            continue;
        };
        match &o.value {
            PostValue::Bool(b) => {
                if let Some(x) = f.try_downcast_mut::<bool>() {
                    *x = *b;
                }
            }
            PostValue::Number(n) => {
                if let Some(x) = f.try_downcast_mut::<f32>() {
                    *x = *n;
                } else if let Some(x) = f.try_downcast_mut::<u32>() {
                    *x = n.round().max(0.0) as u32;
                } else if let Some(x) = f.try_downcast_mut::<i32>() {
                    *x = n.round() as i32;
                }
            }
            PostValue::Vector([x, y, z]) => {
                if let Some(c) = f.try_downcast_mut::<crate::components::Color>() {
                    *c = crate::components::Color::rgb(*x, *y, *z);
                } else if let Some(v) = f.try_downcast_mut::<Vec3>() {
                    *v = Vec3::new(*x, *y, *z);
                }
            }
            PostValue::Choice(name) => {
                let known = f.get_represented_type_info().is_some_and(
                    |i| matches!(i, bevy_reflect::TypeInfo::Enum(e) if e.variant(name).is_some()),
                );
                if known {
                    let unit = bevy_reflect::enums::DynamicEnum::new(
                        name.as_str(),
                        bevy_reflect::enums::DynamicVariant::Unit,
                    );
                    let _ = f.try_apply(&unit);
                }
            }
        }
    }
}

/// How much `v` (on an entity at `world`) counts for a camera at `at`: 0 to 1.
pub fn weight(v: &Volume, world: Mat4, at: Vec3) -> f32 {
    let w = v.weight.clamp(0.0, 1.0);
    if v.mode == VolumeMode::Global {
        return w;
    }
    let d = distance(v, world, at);
    if d <= 0.0 {
        return w;
    }
    let blend = v.blend_distance.max(0.0);
    if d >= blend {
        return 0.0;
    }
    // As the inverse square of the way in: a gentle start, full at the shape's edge.
    w * (1.0 - (d * d) / (blend * blend))
}

/// How far `at` is from a local volume's shape (0 inside), in world units.
fn distance(v: &Volume, world: Mat4, at: Vec3) -> f32 {
    shape_distance(v.shape, v.size, v.radius, world, at)
}

/// How far `at` is from a box of `size` or a sphere of `radius` on an entity at `world` (0
/// inside), in world units: local volumes' and reverb zones' shapes.
pub fn shape_distance(shape: VolumeShape, size: Vec3, radius: f32, world: Mat4, at: Vec3) -> f32 {
    match shape {
        VolumeShape::Box => {
            let inv = world.inverse();
            if !inv.is_finite() {
                return f32::INFINITY;
            }
            let half = size.abs() * 0.5;
            let local = inv.transform_point3(at);
            let nearest = local.clamp(-half, half);
            world.transform_point3(nearest).distance(at)
        }
        VolumeShape::Sphere => {
            let (scale, _, center) = world.to_scale_rotation_translation();
            let r = radius.abs() * scale.abs().max_element();
            (center.distance(at) - r).max(0.0)
        }
    }
}

/// The volumes reaching a camera at `at` that sees the layers in `mask`, in the order they
/// blend (the lower priority first, globals before locals on ties): their profile, weight,
/// and what scripts set on it (`Volume::overrides`).
pub fn volumes_at(
    scene: &Scene,
    at: Vec3,
    mask: u32,
) -> Vec<(PostProfileRef, f32, Vec<crate::settings::PostOverride>)> {
    let mut found: Vec<(f32, bool, Entity, Volume)> = scene
        .active_with::<Volume>()
        .into_iter()
        .filter(|&e| scene.get_ref::<Volume>(e).is_some_and(|v| v.enabled))
        .filter(|&e| mask & (1u32 << (scene.layer(e) & 31)) != 0)
        .filter_map(|e| {
            let v = scene.get::<Volume>(e)?;
            Some((v.priority, v.mode == VolumeMode::Local, e, v))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    found
        .into_iter()
        .filter_map(|(_, _, e, v)| {
            let w = weight(&v, scene.global_matrix(e), at);
            (w > 0.0).then(|| (v.profile.clone(), w, v.overrides.clone()))
        })
        .collect()
}

/// The project's own effects (`PostProfile::custom`) of `over` blended into `acc` by `t`: an
/// effect both have goes from `acc`'s strength towards `over`'s; one only `over` has fades in.
pub fn blend_effects(
    acc: &mut Vec<crate::components::CustomEffect>,
    over: &[crate::components::CustomEffect],
    t: f32,
) {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return;
    }
    for e in over.iter().filter(|e| e.enabled) {
        match acc.iter_mut().find(|a| a.material == e.material) {
            Some(a) => {
                let from = if a.enabled { a.intensity } else { 0.0 };
                a.intensity = from + (e.intensity - from) * t;
                a.enabled = true;
            }
            None => acc.push(crate::components::CustomEffect {
                intensity: e.intensity * t,
                ..e.clone()
            }),
        }
    }
}

/// Blends `over` into `acc` by `t` (0 to 1): each effect `over` turns on moves `acc`'s
/// towards its values (an effect `acc` had off starts from its neutral values: no bloom, no
/// vignette…); effects `over` turns off ([`PostProfile::turned_off`]) fade out of `acc`,
/// towards their neutral values, off once `t` reaches 1; effects `over` doesn't have don't
/// change. Numbers and colours are interpolated; choices (a tonemapper, an anti-aliasing
/// method) are taken as soon as `t > 0`.
pub fn blend(acc: &mut PostProfile, over: &PostProfile, t: f32) {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return;
    }
    let neutral = over.neutral();
    let acc_neutral = acc.neutral();
    let (
        ReflectMut::Struct(a),
        ReflectRef::Struct(o),
        ReflectRef::Struct(n),
        ReflectRef::Struct(an),
    ) = (
        acc.reflect_mut(),
        over.reflect_ref(),
        neutral.reflect_ref(),
        acc_neutral.reflect_ref(),
    )
    else {
        return;
    };
    for i in 0..o.field_len() {
        let (Some(oe), Some(ne)) = (o.field_at(i), n.field_at(i)) else {
            continue;
        };
        if !enabled(oe) {
            let off = o
                .name_at(i)
                .is_some_and(|name| over.turned_off.iter().any(|f| f == name));
            if off
                && let (Some(ae), Some(ane)) = (a.field_at_mut(i), an.field_at(i))
                && enabled(ae)
            {
                lerp(ae, ane, t);
                if t >= 1.0 {
                    set_disabled(ae);
                }
            }
            continue;
        }
        let Some(ae) = a.field_at_mut(i) else {
            continue;
        };
        if !enabled(ae) {
            let _ = ae.try_apply(ne);
        }
        lerp(ae, oe, t);
        set_enabled(ae);
    }
}

fn enabled(effect: &dyn PartialReflect) -> bool {
    match effect.reflect_ref() {
        ReflectRef::Struct(s) => s
            .field("enabled")
            .and_then(|f| f.try_downcast_ref::<bool>())
            .copied()
            .unwrap_or(false),
        _ => false,
    }
}

fn set_enabled(effect: &mut dyn PartialReflect) {
    set_on(effect, true);
}

fn set_disabled(effect: &mut dyn PartialReflect) {
    set_on(effect, false);
}

fn set_on(effect: &mut dyn PartialReflect, value: bool) {
    if let ReflectMut::Struct(s) = effect.reflect_mut()
        && let Some(on) = s
            .field_mut("enabled")
            .and_then(|f| f.try_downcast_mut::<bool>())
    {
        *on = value;
    }
}

/// `a` moved towards `b` by `t`: numbers (in structs too, colours) interpolated, the rest
/// taken from `b`. `enabled` flags are left alone.
fn lerp(a: &mut dyn PartialReflect, b: &dyn PartialReflect, t: f32) {
    if let (Some(x), Some(y)) = (a.try_downcast_mut::<f32>(), b.try_downcast_ref::<f32>()) {
        *x += (y - *x) * t;
        return;
    }
    match (a.reflect_mut(), b.reflect_ref()) {
        (ReflectMut::Struct(sa), ReflectRef::Struct(sb)) => {
            for i in 0..sb.field_len() {
                if sb.name_at(i) == Some("enabled") {
                    continue;
                }
                if let (Some(fa), Some(fb)) = (sa.field_at_mut(i), sb.field_at(i)) {
                    lerp(fa, fb, t);
                }
            }
        }
        _ => {
            let _ = a.try_apply(b);
        }
    }
}

#[cfg(test)]
mod override_tests {
    use super::*;
    use crate::settings::{PostOverride, PostValue, QualityLevel};

    /// Every effect is there with its settings, of the right kinds; curves aren't.
    #[test]
    fn effects_list_their_settings() {
        let all = post_settings();
        let effect = |name: &str| {
            all.iter()
                .find(|(n, _)| n == name)
                .map(|(_, f)| f.clone())
                .unwrap_or_default()
        };
        let kind = |e: &str, f: &str| effect(e).into_iter().find(|(n, _)| n == f).map(|(_, k)| k);
        assert_eq!(
            all.len(),
            16,
            "{:?}",
            all.iter().map(|(n, _)| n).collect::<Vec<_>>()
        );
        assert_eq!(kind("bloom", "enabled"), Some(SettingKind::Boolean));
        assert_eq!(kind("bloom", "intensity"), Some(SettingKind::Number));
        assert_eq!(kind("bloom", "tint"), Some(SettingKind::Vector));
        assert_eq!(kind("local_exposure", "limit"), Some(SettingKind::Number));
        assert_eq!(kind("color_grading", "lift"), Some(SettingKind::Vector));
        assert_eq!(
            kind("global_illumination", "rays"),
            Some(SettingKind::Number)
        );
        assert_eq!(
            kind("ambient_occlusion", "quality"),
            Some(SettingKind::Choice(vec![
                "Low".into(),
                "Medium".into(),
                "High".into()
            ]))
        );
        assert_eq!(kind("color_grading", "master_curve"), None, "curves aren't");
        assert!(effect("custom").is_empty() && effect("turned_off").is_empty());
    }

    /// Scripts' values land on the profile, the last one winning; what doesn't fit is left out.
    #[test]
    fn overrides_have_the_last_word() {
        let mut p = PostProfile::default();
        let set = |path: &str, value: PostValue| PostOverride {
            path: path.to_owned(),
            value,
        };
        apply_overrides(
            &mut p,
            &[
                set("bloom.enabled", PostValue::Bool(true)),
                set("bloom.intensity", PostValue::Number(0.2)),
                set("bloom.intensity", PostValue::Number(0.9)),
                set("bloom.tint", PostValue::Vector([1.0, 0.5, 0.25])),
                set(
                    "ambient_occlusion.quality",
                    PostValue::Choice("High".into()),
                ),
                set("global_illumination.rays", PostValue::Number(3.6)),
                set("color_grading.gain", PostValue::Vector([1.1, 1.0, 0.9])),
                // Not settings, or of another kind: left out.
                set("bloom.nothing", PostValue::Number(1.0)),
                set("vignette.intensity", PostValue::Bool(true)),
                set("reflections.quality", PostValue::Choice("Ultra".into())),
            ],
        );
        assert!(p.bloom.enabled && p.has_effect("bloom"));
        assert_eq!(p.bloom.intensity, 0.9);
        // Off: in the profile, turned off (the volume fades it out of what's under it).
        apply_overrides(&mut p, &[set("bloom.enabled", PostValue::Bool(false))]);
        assert!(!p.bloom.enabled && p.turned_off.contains(&"bloom".to_owned()));
        assert_eq!(
            (p.bloom.tint.r, p.bloom.tint.g, p.bloom.tint.b),
            (1.0, 0.5, 0.25)
        );
        assert_eq!(p.ambient_occlusion.quality, QualityLevel::High);
        assert_eq!(p.global_illumination.rays, 4);
        assert_eq!(p.color_grading.gain, Vec3::new(1.1, 1.0, 0.9));
        let fresh = PostProfile::default();
        assert_eq!(p.vignette.intensity, fresh.vignette.intensity);
        assert_eq!(p.reflections.quality, fresh.reflections.quality);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::{Color, Tonemapper};

    fn local_box(size: f32, blend: f32) -> Volume {
        Volume {
            mode: VolumeMode::Local,
            size: Vec3::splat(size),
            blend_distance: blend,
            ..Default::default()
        }
    }

    #[test]
    fn local_volumes_weigh_by_where_the_camera_is() {
        let v = local_box(2.0, 2.0);
        let at = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));
        assert_eq!(weight(&v, at, Vec3::new(10.5, 0.0, 0.0)), 1.0, "inside");
        assert_eq!(
            weight(&v, at, Vec3::new(14.0, 0.0, 0.0)),
            0.0,
            "beyond the blend"
        );
        let half_way = weight(&v, at, Vec3::new(12.0, 0.0, 0.0));
        assert!((half_way - 0.75).abs() < 1e-4, "{half_way}");
        // Scaled with its entity.
        let big = at * Mat4::from_scale(Vec3::splat(4.0));
        assert_eq!(weight(&v, big, Vec3::new(13.5, 0.0, 0.0)), 1.0);
        let sphere = Volume {
            shape: VolumeShape::Sphere,
            radius: 1.0,
            ..local_box(0.0, 0.0)
        };
        assert_eq!(weight(&sphere, at, Vec3::new(10.9, 0.0, 0.0)), 1.0);
        assert_eq!(
            weight(&sphere, at, Vec3::new(11.1, 0.0, 0.0)),
            0.0,
            "no blend"
        );
        let global = Volume {
            weight: 0.4,
            ..Default::default()
        };
        assert_eq!(weight(&global, at, Vec3::splat(1e6)), 0.4);
    }

    /// A volume's own effects fade in by its weight; one the base has too moves towards the
    /// volume's strength.
    /// A volume's lookup table fades in: the table its own, how much of it shows blended from
    /// none.
    #[test]
    fn lookup_tables_fade_in() {
        let mut acc = PostProfile::default();
        let mut over = PostProfile::default();
        over.color_grading.enabled = true;
        over.color_grading.lookup = crate::components::TextureRef::new("warm");
        blend(&mut acc, &over, 0.25);
        assert!(acc.color_grading.enabled);
        assert_eq!(acc.color_grading.lookup.0, "warm");
        assert!((acc.color_grading.lookup_contribution - 0.25).abs() < 1e-6);
    }

    #[test]
    fn custom_effects_blend_by_weight() {
        use crate::components::{CustomEffect, MaterialRef};
        let effect = |m: &str, intensity: f32| CustomEffect {
            enabled: true,
            material: MaterialRef::new(m),
            intensity,
        };
        let mut acc = vec![effect("a", 1.0)];
        let over = vec![
            effect("a", 0.0),
            effect("b", 0.8),
            CustomEffect {
                enabled: false,
                ..effect("c", 1.0)
            },
        ];
        blend_effects(&mut acc, &over, 0.5);
        assert_eq!(acc.len(), 2, "disabled ones don't come in");
        assert_eq!(acc[0].intensity, 0.5);
        assert!((acc[1].intensity - 0.4).abs() < 1e-6);
        blend_effects(&mut acc, &over, 0.0);
        assert_eq!(acc[0].intensity, 0.5, "no weight, no change");
    }

    /// An effect a volume's profile turns off goes from what's under it, fading out by the
    /// volume's weight; one it doesn't have stays (the default profile's ambient occlusion
    /// under a profile that only removed it).
    #[test]
    fn effects_a_profile_turns_off_fade_out() {
        let mut base = PostProfile::default();
        base.ambient_occlusion.enabled = true;
        base.ambient_occlusion.intensity = 1.0;
        let mut over = PostProfile::default();
        over.set_effect("ambient_occlusion", false);
        assert!(over.has_effect("ambient_occlusion"));
        let mut half = base.clone();
        blend(&mut half, &over, 0.5);
        assert!(half.ambient_occlusion.enabled);
        assert!((half.ambient_occlusion.intensity - 0.5).abs() < 1e-5);
        let mut full = base.clone();
        blend(&mut full, &over, 1.0);
        assert!(!full.ambient_occlusion.enabled, "off");
        // Removed from the profile: what's under it stays.
        over.remove_effect("ambient_occlusion");
        assert!(!over.has_effect("ambient_occlusion"));
        let mut kept = base.clone();
        blend(&mut kept, &over, 1.0);
        assert_eq!(kept.ambient_occlusion, base.ambient_occlusion);
        // Saved and read back.
        over.set_effect("vignette", false);
        let Ok(again) = PostProfile::from_ron(&over.to_ron()) else {
            unreachable!("it reads");
        };
        assert_eq!(again.turned_off, vec!["vignette".to_owned()]);
    }

    #[test]
    fn only_the_effects_a_profile_turns_on_blend() {
        let mut base = PostProfile::default();
        base.bloom.enabled = true;
        base.bloom.intensity = 1.0;
        base.tonemapping.enabled = true;
        base.vignette.enabled = false;
        // A profile with only a vignette (and another tonemapper).
        let mut over = PostProfile::default();
        over.bloom.enabled = false;
        over.exposure.enabled = false;
        over.ambient_occlusion.enabled = false;
        over.reflections.enabled = false;
        over.tonemapping.enabled = true;
        over.tonemapping.mode = Tonemapper::Aces;
        over.vignette.enabled = true;
        over.vignette.intensity = 0.8;
        over.vignette.color = Color::rgb(1.0, 0.0, 0.0);
        let mut acc = base.clone();
        blend(&mut acc, &over, 0.5);
        assert_eq!(acc.bloom.intensity, 1.0, "bloom is left as it was");
        assert!(acc.vignette.enabled);
        assert!(
            (acc.vignette.intensity - 0.4).abs() < 1e-5,
            "from no vignette"
        );
        assert!((acc.vignette.color.g - 0.0).abs() < 1e-5);
        assert_eq!(acc.tonemapping.mode, Tonemapper::Aces, "choices switch");
        // Fully: its values.
        let mut full = base.clone();
        blend(&mut full, &over, 1.0);
        assert_eq!(full.vignette, over.vignette);
        // Not at all: nothing changes.
        let mut none = base.clone();
        blend(&mut none, &over, 0.0);
        assert_eq!(none, base);
        // Both on: halfway between.
        let mut brighter = PostProfile::default();
        brighter.bloom.enabled = true;
        brighter.bloom.intensity = 3.0;
        let mut acc = base;
        blend(&mut acc, &brighter, 0.5);
        assert!((acc.bloom.intensity - 2.0).abs() < 1e-5);
    }

    #[test]
    fn volumes_reach_cameras_by_priority_mask_and_place() {
        let mut scene = Scene::new("t");
        let global = scene.spawn("Global", None);
        scene.insert(
            global,
            Volume {
                profile: PostProfileRef::new("g"),
                priority: 1.0,
                ..Default::default()
            },
        );
        let local = scene.spawn("Local", None);
        scene.insert(
            local,
            Volume {
                profile: PostProfileRef::new("l"),
                ..local_box(2.0, 0.0)
            },
        );
        let names = |v: Vec<(PostProfileRef, f32, Vec<crate::settings::PostOverride>)>| {
            v.into_iter().map(|(p, ..)| p.0).collect::<Vec<String>>()
        };
        assert_eq!(names(volumes_at(&scene, Vec3::ZERO, u32::MAX)), ["l", "g"]);
        assert_eq!(
            names(volumes_at(&scene, Vec3::splat(5.0), u32::MAX)),
            ["g"],
            "outside the local one"
        );
        scene.set_layer(global, 3);
        assert_eq!(names(volumes_at(&scene, Vec3::ZERO, !(1 << 3))), ["l"]);
        scene.set_active(local, false);
        assert!(volumes_at(&scene, Vec3::ZERO, !(1 << 3)).is_empty());
    }
}
