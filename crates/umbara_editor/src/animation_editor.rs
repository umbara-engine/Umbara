//! The Inspector of an animation clip (`.uanim`): its tracks, each with the entity it moves
//! (a path from the animated one), the property and its keys (time, value, interpolation).

use egui::{RichText, Ui};
use glam::Vec3;
use umbara_scene::animation::{
    AnimationClip, AnimationEvent, AnimationTrack, Interpolation, KeyValue, Keyframe,
};
use umbara_scene::components::Color;

use crate::inspector::{self, Context, Kind};
use crate::number::{NumberOpts, number};
use crate::theme::Tokens;
use crate::widgets;

/// Properties tracks are often made for, with the value their keys start from.
fn common() -> Vec<(&'static str, KeyValue)> {
    vec![
        ("Transform.position", KeyValue::Vector(Vec3::ZERO)),
        ("Transform.rotation", KeyValue::Vector(Vec3::ZERO)),
        ("Transform.scale", KeyValue::Vector(Vec3::ONE)),
        (umbara_scene::animation::ACTIVE, KeyValue::Bool(true)),
        (
            "Mesh Renderer.color",
            KeyValue::Color(Color::rgb(1.0, 1.0, 1.0)),
        ),
        ("Mesh Renderer.texture", KeyValue::Text(String::new())),
        ("Light.intensity", KeyValue::Number(1.0)),
        ("Light.color", KeyValue::Color(Color::rgb(1.0, 1.0, 1.0))),
        ("UI Rect.position", KeyValue::Vector(Vec3::ZERO)),
        ("UI Image.color", KeyValue::Color(Color::rgb(1.0, 1.0, 1.0))),
        ("UI Image.color.a", KeyValue::Number(1.0)),
        ("UI Image.texture", KeyValue::Text(String::new())),
        ("UI Text.color.a", KeyValue::Number(1.0)),
        ("Audio Source.volume", KeyValue::Number(1.0)),
    ]
}

/// The clip `guid`'s tracks and keys, edited (written back when changed).
pub fn clip_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<String> {
    crate::asset_inspector::edit_text_asset(
        ui,
        guid,
        ctx,
        AnimationClip::from_ron,
        |c: &AnimationClip| c.to_ron(),
        |ui, clip, ctx| {
            let before = clip.clone();
            tracks_ui(ui, clip, ctx);
            events_ui(ui, clip);
            for t in &mut clip.tracks {
                t.sort();
            }
            *clip != before
        },
    )
}

/// The clip's events: when, their name and value (what scripts hear).
fn events_ui(ui: &mut Ui, clip: &mut AnimationClip) {
    let t = Tokens::get(ui.ctx());
    ui.add_space(8.0);
    ui.label(RichText::new("Events").strong());
    ui.label(
        RichText::new(
            "Scripts on the animated entity hear each as the clip plays past it: \
             on_animation_event(name, value).",
        )
        .size(11.5)
        .color(t.text_faint),
    );
    let mut remove = None;
    for (i, ev) in clip.events.iter_mut().enumerate() {
        ui.push_id(("event", i), |ui| {
            ui.horizontal(|ui| {
                number(
                    ui,
                    &mut ev.time,
                    NumberOpts {
                        speed: 0.01,
                        decimals: 2,
                        width: Some(56.0),
                        ..Default::default()
                    },
                );
                ev.time = ev.time.max(0.0);
                ui.add(
                    widgets::text_field(&mut ev.name)
                        .hint_text("name")
                        .desired_width(110.0),
                );
                ui.add(
                    widgets::text_field(&mut ev.value)
                        .hint_text("value")
                        .desired_width(90.0),
                );
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        clip.events.remove(i);
    }
    if ui.small_button("Add Event").clicked() {
        clip.events.push(AnimationEvent {
            time: 0.0,
            name: format!("event{}", clip.events.len() + 1),
            value: String::new(),
        });
    }
}

fn tracks_ui(ui: &mut Ui, clip: &mut AnimationClip, ctx: &mut Context) {
    let t = Tokens::get(ui.ctx());
    ui.label(
        RichText::new(format!(
            "{} s · {} track{}. An Animation component plays it on its entity; a track's path \
             names a child (Arm/Hand), empty for the entity itself.",
            clip.length(),
            clip.tracks.len(),
            if clip.tracks.len() == 1 { "" } else { "s" }
        ))
        .size(11.5)
        .color(t.text_faint),
    );
    ui.add_space(6.0);
    let mut remove_track = None;
    for (i, track) in clip.tracks.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&track.property).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Remove Track").clicked() {
                            remove_track = Some(i);
                        }
                    });
                });
                inspector::row(
                    ui,
                    "Path",
                    false,
                    Some("A child by names: Arm/Hand"),
                    |ui| {
                        ui.add(widgets::text_field(&mut track.path).desired_width(f32::INFINITY));
                    },
                );
                inspector::row(ui, "Property", false, Some("Component.field"), |ui| {
                    ui.add(widgets::text_field(&mut track.property).desired_width(f32::INFINITY));
                });
                keys_ui(ui, track, ctx);
            });
        });
        ui.add_space(4.0);
    }
    if let Some(i) = remove_track {
        clip.tracks.remove(i);
    }
    let resp = ui.button("Add Track");
    egui::Popup::menu(&resp).show(|ui| {
        for (property, value) in common() {
            if ui.button(property).clicked() {
                clip.tracks.push(AnimationTrack {
                    path: String::new(),
                    property: property.to_owned(),
                    keys: vec![Keyframe {
                        time: 0.0,
                        value,
                        interpolation: if property.ends_with("texture") {
                            Interpolation::Step
                        } else {
                            Interpolation::Linear
                        },
                    }],
                });
            }
        }
    });
}

fn keys_ui(ui: &mut Ui, track: &mut AnimationTrack, ctx: &mut Context) {
    let texture = track.property.ends_with("texture");
    let mut remove = None;
    egui::Grid::new("keys")
        .num_columns(4)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            ui.label(RichText::new("Time").size(11.5));
            ui.label(RichText::new("Value").size(11.5));
            ui.label(RichText::new("Curve").size(11.5));
            ui.label("");
            ui.end_row();
            for (k, key) in track.keys.iter_mut().enumerate() {
                ui.push_id(k, |ui| {
                    number(
                        ui,
                        &mut key.time,
                        NumberOpts {
                            speed: 0.01,
                            range: Some((0.0, 3600.0)),
                            decimals: 2,
                            suffix: " s",
                            width: Some(64.0),
                            mixed: false,
                        },
                    );
                });
                ui.push_id(("v", k), |ui| value_ui(ui, &mut key.value, texture, ctx));
                ui.push_id(("i", k), |ui| {
                    widgets::combo("curve")
                        .selected_text(format!("{:?}", key.interpolation))
                        .width(80.0)
                        .show_ui(ui, |ui| {
                            for i in [
                                Interpolation::Linear,
                                Interpolation::Smooth,
                                Interpolation::Step,
                            ] {
                                ui.selectable_value(&mut key.interpolation, i, format!("{i:?}"));
                            }
                        });
                });
                if ui
                    .small_button("×")
                    .on_hover_text("Remove this key")
                    .clicked()
                {
                    remove = Some(k);
                }
                ui.end_row();
            }
        });
    if let Some(k) = remove {
        track.keys.remove(k);
    }
    if ui.small_button("Add Key").clicked() {
        // After the last, a second later, with its value.
        let next = track.keys.last().map_or(
            Keyframe {
                time: 0.0,
                value: KeyValue::Number(0.0),
                interpolation: Interpolation::Linear,
            },
            |k| Keyframe {
                time: k.time + 1.0,
                ..k.clone()
            },
        );
        track.keys.push(next);
    }
}

pub(crate) fn value_ui(ui: &mut Ui, value: &mut KeyValue, texture: bool, ctx: &mut Context) {
    match value {
        KeyValue::Number(n) => {
            number(
                ui,
                n,
                NumberOpts {
                    speed: 0.01,
                    decimals: 2,
                    width: Some(80.0),
                    ..Default::default()
                },
            );
        }
        KeyValue::Vector(v) => {
            ui.horizontal(|ui| {
                for c in [&mut v.x, &mut v.y, &mut v.z] {
                    number(
                        ui,
                        c,
                        NumberOpts {
                            speed: 0.02,
                            decimals: 2,
                            width: Some(56.0),
                            ..Default::default()
                        },
                    );
                }
            });
        }
        KeyValue::Color(c) => {
            let mut rgb = [c.r, c.g, c.b];
            if crate::color_field::rgb(ui, &mut rgb) {
                *c = Color::rgb(rgb[0], rgb[1], rgb[2]);
            }
        }
        KeyValue::Bool(b) => {
            widgets::checkbox(ui, b, 20.0);
        }
        KeyValue::Text(s) if texture => {
            ui.set_width(200.0);
            inspector::asset_picker(ui, egui::Id::new("key-texture"), s, Kind::Texture, ctx);
        }
        KeyValue::Text(s) => {
            ui.add(widgets::text_field(s).desired_width(160.0));
        }
        // From a model: shown as the Inspector shows rotations.
        KeyValue::Rotation(q) => {
            let (y, x, z) = q.to_euler(glam::EulerRot::YXZ);
            ui.label(format!(
                "{:.1}  {:.1}  {:.1}",
                x.to_degrees(),
                y.to_degrees(),
                z.to_degrees()
            ));
        }
    }
}

// ---- Animator controllers ----

use umbara_scene::animator::{
    ANY_STATE, AnimatorController, AnimatorLayer, BlendTree, Condition, ConditionOp, Motion,
    Parameter, ParameterKind, State, Transition,
};

/// The controller `guid`: its parameters, states and transitions, edited.
pub fn animator_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<String> {
    if ui
        .button("Open in Animator")
        .on_hover_text("Its states and transitions as a graph")
        .clicked()
        && let Some(path) = ctx.db.path(guid)
    {
        ctx.pending = Some(crate::inspector::Action::OpenAnimator(path.to_owned()));
    }
    ui.add_space(4.0);
    crate::asset_inspector::edit_text_asset(
        ui,
        guid,
        ctx,
        AnimatorController::from_ron,
        |c: &AnimatorController| c.to_ron(),
        |ui, c, ctx| {
            let before = c.clone();
            controller_ui(ui, c, ctx);
            *c != before
        },
    )
}

/// A drop-down of names; true when changed.
fn pick(ui: &mut Ui, id: &str, value: &mut String, names: &[String]) -> bool {
    let mut changed = false;
    widgets::combo(id)
        .selected_text(if value.is_empty() {
            "—"
        } else {
            value.as_str()
        })
        .width(130.0)
        .show_ui(ui, |ui| {
            for n in names {
                if ui.selectable_label(n == value, n).clicked() && n != value {
                    value.clone_from(n);
                    changed = true;
                }
            }
        });
    changed
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(text).strong());
    ui.add_space(2.0);
}

fn small_number(ui: &mut Ui, v: &mut f32) {
    number(
        ui,
        v,
        NumberOpts {
            speed: 0.01,
            decimals: 2,
            width: Some(60.0),
            ..Default::default()
        },
    );
}

fn controller_ui(ui: &mut Ui, c: &mut AnimatorController, ctx: &mut Context) {
    let t = Tokens::get(ui.ctx());
    ui.label(
        RichText::new(
            "States play clips; transitions go from one to another when their conditions on \
             the parameters hold (scripts set them: self.animator:set_float…).",
        )
        .size(11.5)
        .color(t.text_faint),
    );
    parameters_ui(ui, c);
    let params: Vec<String> = c.parameters.iter().map(|p| p.name.clone()).collect();
    let floats: Vec<String> = c
        .parameters
        .iter()
        .filter(|p| matches!(p.kind, ParameterKind::Float | ParameterKind::Int))
        .map(|p| p.name.clone())
        .collect();
    states_ui(ui, &mut c.states, &mut c.default_state, &floats, ctx);
    transitions_ui(ui, &c.states, &mut c.transitions, &params, &t);
    layers_ui(ui, &mut c.layers, &params, &floats, ctx, &t);
}

/// Layers over the base one: each its weight, mask, states and transitions.
fn layers_ui(
    ui: &mut Ui,
    layers: &mut Vec<AnimatorLayer>,
    params: &[String],
    floats: &[String],
    ctx: &mut Context,
    t: &Tokens,
) {
    heading(ui, "Layers");
    ui.label(
        RichText::new(
            "Over the states above (the base layer): each plays its own states, over what's \
             under it by its weight, only on the entities its mask names (all if none).",
        )
        .size(11.5)
        .color(t.text_faint),
    );
    let mut remove = None;
    for (i, l) in layers.iter_mut().enumerate() {
        ui.push_id(("layer", i), |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(widgets::text_field(&mut l.name).desired_width(140.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                inspector::row(ui, "Weight", false, Some("0 to 1"), |ui| {
                    small_number(ui, &mut l.weight);
                    l.weight = l.weight.clamp(0.0, 1.0);
                });
                let mut drop = None;
                for (k, m) in l.mask.iter_mut().enumerate() {
                    ui.push_id(("mask", k), |ui| {
                        inspector::row(
                            ui,
                            "Mask",
                            false,
                            Some("A path: it and what's under it"),
                            |ui| {
                                ui.add(
                                    widgets::text_field(m)
                                        .hint_text("Armature/Hips/Spine")
                                        .desired_width(150.0),
                                );
                                if ui.small_button("×").clicked() {
                                    drop = Some(k);
                                }
                            },
                        );
                    });
                }
                if let Some(k) = drop {
                    l.mask.remove(k);
                }
                if ui.small_button("Add Mask Path").clicked() {
                    l.mask.push(String::new());
                }
                egui::CollapsingHeader::new("States and transitions")
                    .default_open(true)
                    .show(ui, |ui| {
                        states_ui(ui, &mut l.states, &mut l.default_state, floats, ctx);
                        transitions_ui(ui, &l.states, &mut l.transitions, params, t);
                    });
            });
        });
    }
    if let Some(i) = remove {
        layers.remove(i);
    }
    if ui.small_button("Add Layer").clicked() {
        layers.push(AnimatorLayer {
            name: format!("Layer {}", layers.len() + 1),
            ..Default::default()
        });
    }
}

pub(crate) fn parameters_ui(ui: &mut Ui, c: &mut AnimatorController) {
    heading(ui, "Parameters");
    let mut remove = None;
    for (i, p) in c.parameters.iter_mut().enumerate() {
        ui.push_id(("param", i), |ui| {
            ui.horizontal(|ui| {
                ui.add(widgets::text_field(&mut p.name).desired_width(120.0));
                widgets::combo("kind")
                    .selected_text(format!("{:?}", p.kind))
                    .width(80.0)
                    .show_ui(ui, |ui| {
                        use ParameterKind as K;
                        for k in [K::Float, K::Int, K::Bool, K::Trigger] {
                            ui.selectable_value(&mut p.kind, k, format!("{k:?}"));
                        }
                    });
                match p.kind {
                    ParameterKind::Bool | ParameterKind::Trigger => {
                        let mut on = p.default != 0.0;
                        if widgets::checkbox(ui, &mut on, 20.0).changed() {
                            p.default = f32::from(u8::from(on));
                        }
                    }
                    _ => small_number(ui, &mut p.default),
                }
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        c.parameters.remove(i);
    }
    if ui.small_button("Add Parameter").clicked() {
        c.parameters.push(Parameter {
            name: format!("param{}", c.parameters.len() + 1),
            ..Default::default()
        });
    }
}

fn states_ui(
    ui: &mut Ui,
    states: &mut Vec<State>,
    default_state: &mut String,
    floats: &[String],
    ctx: &mut Context,
) {
    heading(ui, "States");
    let mut remove = None;
    for (i, s) in states.iter_mut().enumerate() {
        ui.push_id(("state", i), |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(widgets::text_field(&mut s.name).desired_width(140.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                state_fields_ui(ui, s, floats, ctx);
            });
        });
    }
    if let Some(i) = remove {
        states.remove(i);
    }
    if ui.small_button("Add State").clicked() {
        states.push(State {
            name: format!("State {}", states.len() + 1),
            ..Default::default()
        });
    }
    let names: Vec<String> = states.iter().map(|s| s.name.clone()).collect();
    inspector::row(ui, "Default State", false, Some("Where it starts"), |ui| {
        pick(ui, "default", default_state, &names);
    });
}

/// A blend tree's parameter and its clips, each where it sits along it.
fn blend_ui(ui: &mut Ui, b: &mut BlendTree, floats: &[String], ctx: &mut Context) {
    inspector::row(
        ui,
        "Parameter",
        false,
        Some("A float the clips sit along"),
        |ui| {
            pick(ui, "blend-param", &mut b.parameter, floats);
        },
    );
    let mut remove = None;
    for (k, m) in b.motions.iter_mut().enumerate() {
        ui.push_id(("motion", k), |ui| {
            inspector::row(
                ui,
                "Motion",
                false,
                Some("Its clip and where it sits"),
                |ui| {
                    small_number(ui, &mut m.threshold);
                    // Room left for the remove button.
                    let w = (ui.available_width() - 28.0).max(60.0);
                    ui.allocate_ui(egui::vec2(w, 20.0), |ui| {
                        inspector::asset_picker(
                            ui,
                            egui::Id::new("motion-clip"),
                            &mut m.clip,
                            Kind::AnimationClip,
                            ctx,
                        );
                    });
                    if crate::icons::small_button(ui, "x", "Remove the motion").clicked() {
                        remove = Some(k);
                    }
                },
            );
        });
    }
    if let Some(k) = remove {
        b.motions.remove(k);
    }
    if ui.small_button("Add Motion").clicked() {
        let next = b
            .motions
            .iter()
            .map(|m| m.threshold)
            .fold(-1.0f32, f32::max)
            + 1.0;
        b.motions.push(Motion {
            clip: String::new(),
            threshold: next.max(0.0),
        });
    }
}

fn transitions_ui(
    ui: &mut Ui,
    states: &[State],
    transitions: &mut Vec<Transition>,
    params: &[String],
    t: &Tokens,
) {
    heading(ui, "Transitions");
    let names: Vec<String> = states.iter().map(|s| s.name.clone()).collect();
    let mut from_names = vec![ANY_STATE.to_owned()];
    from_names.extend(names.iter().cloned());
    let params = params.to_vec();
    let mut remove = None;
    for (i, tr) in transitions.iter_mut().enumerate() {
        ui.push_id(("transition", i), |ui| {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    pick(ui, "from", &mut tr.from, &from_names);
                    ui.label("→");
                    pick(ui, "to", &mut tr.to, &names);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                transition_fields_ui(ui, tr, &params, t);
            });
        });
    }
    if let Some(i) = remove {
        transitions.remove(i);
    }
    if ui.small_button("Add Transition").clicked() {
        transitions.push(Transition {
            from: names
                .first()
                .cloned()
                .unwrap_or_else(|| ANY_STATE.to_owned()),
            to: names.get(1).or(names.first()).cloned().unwrap_or_default(),
            duration: 0.25,
            ..Default::default()
        });
    }
}

/// A state's clip (or blend tree), speed, looping and range.
pub(crate) fn state_fields_ui(ui: &mut Ui, s: &mut State, floats: &[String], ctx: &mut Context) {
    inspector::row(
        ui,
        "Blend Tree",
        false,
        Some("Clips along a parameter, mixed by its value"),
        |ui| {
            let mut on = s.blend.is_some();
            if widgets::checkbox(ui, &mut on, 20.0).changed() {
                s.blend = on.then(|| BlendTree {
                    parameter: floats.first().cloned().unwrap_or_default(),
                    motions: (!s.clip.is_empty())
                        .then(|| Motion {
                            clip: s.clip.clone(),
                            threshold: 0.0,
                        })
                        .into_iter()
                        .collect(),
                });
            }
        },
    );
    match &mut s.blend {
        None => {
            inspector::row(ui, "Clip", false, None, |ui| {
                inspector::asset_picker(
                    ui,
                    egui::Id::new("clip"),
                    &mut s.clip,
                    Kind::AnimationClip,
                    ctx,
                );
            });
        }
        Some(b) => blend_ui(ui, b, floats, ctx),
    }
    inspector::row(ui, "Speed", false, None, |ui| {
        small_number(ui, &mut s.speed)
    });
    inspector::row(ui, "Looping", false, None, |ui| {
        widgets::checkbox(ui, &mut s.looping, 20.0);
    });
    inspector::row(
        ui,
        "Range",
        false,
        Some("Only part of the clip: from and to, in seconds"),
        |ui| {
            let mut on = s.range.is_some();
            if widgets::checkbox(ui, &mut on, 20.0).changed() {
                s.range = on.then_some((0.0, 1.0));
            }
            if let Some((a, b)) = &mut s.range {
                small_number(ui, a);
                small_number(ui, b);
                *a = a.max(0.0);
                *b = b.max(*a);
            }
        },
    );
}

/// A transition's fade, exit time, whether it can be cut short, and its conditions.
pub(crate) fn transition_fields_ui(
    ui: &mut Ui,
    tr: &mut Transition,
    params: &[String],
    t: &Tokens,
) {
    inspector::row(
        ui,
        "Fade",
        false,
        Some("Seconds the two clips blend over"),
        |ui| {
            small_number(ui, &mut tr.duration);
            tr.duration = tr.duration.max(0.0);
        },
    );
    inspector::row(
        ui,
        "Exit Time",
        false,
        Some("Only once the state played this far (1: its end)"),
        |ui| {
            let mut on = tr.exit_time.is_some();
            if widgets::checkbox(ui, &mut on, 20.0).changed() {
                tr.exit_time = on.then_some(1.0);
            }
            if let Some(e) = &mut tr.exit_time {
                small_number(ui, e);
            }
        },
    );
    inspector::row(
        ui,
        "Interruptible",
        false,
        Some("Another transition may cut its fade short"),
        |ui| {
            widgets::checkbox(ui, &mut tr.interruptible, 20.0);
        },
    );
    let mut remove_cond = None;
    for (k, cond) in tr.conditions.iter_mut().enumerate() {
        ui.push_id(("cond", k), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("if").color(t.text_faint));
                pick(ui, "param", &mut cond.parameter, params);
                widgets::combo("op")
                    .selected_text(op_label(cond.op))
                    .width(70.0)
                    .show_ui(ui, |ui| {
                        use ConditionOp as O;
                        for o in [
                            O::IsTrue,
                            O::IsFalse,
                            O::Greater,
                            O::Less,
                            O::Equals,
                            O::NotEqual,
                        ] {
                            ui.selectable_value(&mut cond.op, o, op_label(o));
                        }
                    });
                if !matches!(cond.op, ConditionOp::IsTrue | ConditionOp::IsFalse) {
                    small_number(ui, &mut cond.value);
                }
                if ui.small_button("×").clicked() {
                    remove_cond = Some(k);
                }
            });
        });
    }
    if let Some(k) = remove_cond {
        tr.conditions.remove(k);
    }
    if ui.small_button("Add Condition").clicked() {
        tr.conditions.push(Condition {
            parameter: params.first().cloned().unwrap_or_default(),
            ..Default::default()
        });
    }
}

fn op_label(o: ConditionOp) -> &'static str {
    match o {
        ConditionOp::IsTrue => "is true",
        ConditionOp::IsFalse => "is false",
        ConditionOp::Greater => ">",
        ConditionOp::Less => "<",
        ConditionOp::Equals => "=",
        ConditionOp::NotEqual => "≠",
    }
}
