//! The terrain tools: a Terrain's part of the Inspector (its brushes, its data's layers and
//! size, its neighbours, a heightmap to import) and its brush in the Scene view, painting
//! over every terrain under it as one ground.
//!
//! Brushes change the terrains' data in memory; the files are written when the pointer is
//! let go ([`flush`]), what they held before kept for undo.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{Color32, Pos2, RichText, Stroke, Ui};
use glam::{Vec2, Vec3};
use umbara_assets::AssetDb;
use umbara_scene::components::{Color, Terrain, TerrainDataRef, Transform};
use umbara_scene::history::History;
use umbara_scene::terrain::{
    self, Brush, BrushOp, MAX_LAYERS, RESOLUTIONS, TerrainData, TerrainSet,
};
use umbara_scene::{Entity, Scene};

use crate::inspector::{self, Action, Context, Kind};
use crate::theme::Tokens;

/// What the brush does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// No brush: the Scene view selects and moves as usual.
    #[default]
    None,
    Raise,
    Flatten,
    Smooth,
    Noise,
    Paint,
}

/// The brush: its tool and how it paints. The same for every terrain.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub tool: Tool,
    /// Meters from its middle to its edge.
    pub radius: f32,
    /// How fast it works (0 to 1).
    pub strength: f32,
    /// 0: hard edged; 1: fading from the middle.
    pub falloff: f32,
    /// Flatten: the height it levels to (in the world).
    pub height: f32,
    /// Noise: its features' size in meters.
    pub scale: f32,
    /// Paint: the layer.
    pub layer: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            tool: Tool::None,
            radius: 5.0,
            strength: 0.5,
            falloff: 0.6,
            height: 2.0,
            scale: 8.0,
            layer: 0,
        }
    }
}

fn settings_id() -> egui::Id {
    egui::Id::new("terrain-brush")
}

pub fn settings(ctx: &egui::Context) -> Settings {
    ctx.data(|d| d.get_temp(settings_id()).unwrap_or_default())
}

pub fn set_settings(ctx: &egui::Context, s: Settings) {
    ctx.data_mut(|d| d.insert_temp(settings_id(), s));
}

/// Terrain data changed and not written yet: by GUID, what its file held first.
type Unsaved = HashMap<String, Option<Vec<u8>>>;

fn unsaved_id() -> egui::Id {
    egui::Id::new("terrain-unsaved")
}

/// `guid`'s data is about to change: its file as it is now is kept, for undo.
pub fn note(ctx: &egui::Context, db: &AssetDb, guid: &str) {
    let fresh = !ctx.data(|d| {
        d.get_temp::<std::sync::Arc<Unsaved>>(unsaved_id())
            .is_some_and(|u| u.contains_key(guid))
    });
    if !fresh {
        return;
    }
    let before = db.path(guid).and_then(|p| std::fs::read(p).ok());
    ctx.data_mut(|d| {
        let u = d.get_temp_mut_or_default::<std::sync::Arc<Unsaved>>(unsaved_id());
        std::sync::Arc::make_mut(u).insert(guid.to_owned(), before);
    });
}

/// Whether some terrain data hasn't been written yet.
pub fn unsaved(ctx: &egui::Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<std::sync::Arc<Unsaved>>(unsaved_id())
            .is_some_and(|u| !u.is_empty())
    })
}

/// Writes the changed terrain data once the pointer is let go (an undoable edit each file);
/// returns the errors.
pub fn flush(ctx: &egui::Context, db: &AssetDb, history: &mut History) -> Vec<String> {
    if !unsaved(ctx) || ctx.input(|i| i.pointer.any_down()) {
        return Vec::new();
    }
    let all: std::sync::Arc<Unsaved> = ctx
        .data_mut(|d| d.remove_temp(unsaved_id()))
        .unwrap_or_default();
    let mut errors = Vec::new();
    for (guid, before) in all.iter() {
        let Some(path) = db.path(guid) else {
            continue;
        };
        let Some(data) = terrain::snapshot(guid) else {
            continue;
        };
        history.touch_file_bytes(path, before.clone());
        if let Err(e) = umbara_assets::write_atomic(path, data.to_bytes()) {
            errors.push(format!("{}: {e}", path.display()));
        }
    }
    errors
}

/// The selected entity's terrain, when the brush is on and it has data.
fn brushing(scene: &Scene, selected: Option<Entity>, s: &Settings) -> bool {
    s.tool != Tool::None
        && selected.is_some_and(|e| {
            scene.contains(e)
                && scene
                    .get_ref::<Terrain>(e)
                    .is_some_and(|t| t.enabled && !t.data.0.is_empty())
        })
}

/// What the Scene view does with the brush this frame: where it is, and whether it holds
/// the pointer (the rest of the view's clicks and drags wait).
pub struct SceneBrush {
    pub held: bool,
    /// The pointer is over the ground with the brush on: clicks paint, not select.
    pub over: bool,
}

/// The brush in the Scene view, over the selected terrain (and those beside it): its circle
/// on the ground, and a press (or drag) painting. Shift lowers with Raise; Ctrl+click with
/// Flatten takes the height under the pointer.
pub fn scene_ui(
    ui: &Ui,
    resp: &egui::Response,
    view: &crate::viewport::Proj,
    scene: &Scene,
    selected: Option<Entity>,
    db: &AssetDb,
    alt: bool,
) -> SceneBrush {
    let mut s = settings(ui.ctx());
    if !brushing(scene, selected, &s) {
        return SceneBrush {
            held: false,
            over: false,
        };
    }
    let set = TerrainSet::of(scene);
    let Some(pointer) = ui
        .input(|i| i.pointer.hover_pos())
        .filter(|p| resp.rect.contains(*p))
    else {
        return SceneBrush {
            held: false,
            over: false,
        };
    };
    let (o, d) = view.ray(pointer);
    let Some((hit, _)) = set.raycast(o, d, 1e5) else {
        return SceneBrush {
            held: false,
            over: false,
        };
    };
    // Its circle, laid on the ground.
    let color = match s.tool {
        Tool::Paint => Color32::from_rgb(120, 200, 255),
        _ => Color32::from_rgb(255, 210, 90),
    };
    let ring = |r: f32, stroke: Stroke| {
        let n = 64;
        let points: Vec<Pos2> = (0..=n)
            .filter_map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                let x = hit.x + a.cos() * r;
                let z = hit.z + a.sin() * r;
                let y = set.height_at(x, z).unwrap_or(hit.y);
                view.project(Vec3::new(x, y + 0.02, z))
            })
            .collect();
        if points.len() > 1 {
            ui.painter().add(egui::Shape::line(points, stroke));
        }
    };
    ring(s.radius, Stroke::new(2.0, color));
    if s.falloff > 0.01 {
        ring(
            s.radius * (1.0 - s.falloff).max(0.05),
            Stroke::new(1.0, color.gamma_multiply(0.6)),
        );
    }
    let (down, pressed, shift, command, dt) = ui.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.primary_pressed(),
            i.modifiers.shift,
            i.modifiers.command,
            i.stable_dt.min(0.1),
        )
    });
    if alt || !down {
        return SceneBrush {
            held: false,
            over: true,
        };
    }
    // A press elsewhere (a click on the toolbar over the view) isn't a stroke.
    if !resp.is_pointer_button_down_on() && !resp.dragged() && !pressed {
        return SceneBrush {
            held: false,
            over: true,
        };
    }
    if s.tool == Tool::Flatten && command {
        if pressed {
            s.height = hit.y;
            set_settings(ui.ctx(), s);
        }
        return SceneBrush {
            held: true,
            over: true,
        };
    }
    let rate = s.strength.clamp(0.0, 1.0);
    let op = match s.tool {
        Tool::None => {
            return SceneBrush {
                held: false,
                over: true,
            };
        }
        Tool::Raise => {
            let m = rate * dt * (1.0 + s.radius * 0.5);
            BrushOp::Raise(if shift { -m } else { m })
        }
        Tool::Flatten => BrushOp::Flatten {
            height: s.height,
            strength: (rate * dt * 6.0).min(1.0),
        },
        Tool::Smooth => BrushOp::Smooth((rate * dt * 8.0).min(1.0)),
        Tool::Noise => BrushOp::Noise {
            amount: rate * dt * 2.0 * if shift { -1.0 } else { 1.0 },
            scale: s.scale.max(0.1),
            seed: 7,
        },
        Tool::Paint => BrushOp::Paint {
            layer: s.layer.min(MAX_LAYERS - 1),
            strength: (rate * dt * 6.0).min(1.0),
        },
    };
    let brush = Brush {
        center: Vec2::new(hit.x, hit.z),
        radius: s.radius.max(0.05),
        falloff: s.falloff.clamp(0.0, 1.0),
        op,
    };
    // What it'll touch keeps its file as it was, for undo.
    let reach = brush.radius + 1.0;
    for t in &set.tiles {
        if hit.x + reach >= t.origin.x
            && hit.x - reach <= t.origin.x + t.size.x
            && hit.z + reach >= t.origin.z
            && hit.z - reach <= t.origin.z + t.size.z
        {
            note(ui.ctx(), db, &t.guid);
        }
    }
    set.apply(&brush);
    ui.ctx().request_repaint();
    SceneBrush {
        held: true,
        over: true,
    }
}

/// A row of tool buttons (selected one lit); a click on the lit one turns the brush off.
/// The brush's tools: a button each, its icon over its name (the one picked, clicked again,
/// puts the brush away).
fn tool_bar(ui: &mut Ui, s: &mut Settings) {
    const TOOLS: [(Tool, &str, &str, &str); 5] = [
        (
            Tool::Raise,
            "mountain",
            "Raise",
            "Raise the ground (Shift: lower it)",
        ),
        (
            Tool::Flatten,
            "flatten",
            "Flatten",
            "Flatten to a height (Ctrl+click: take the height under the pointer)",
        ),
        (
            Tool::Smooth,
            "waves",
            "Smooth",
            "Smooth bumps and steps away",
        ),
        (
            Tool::Noise,
            "sparkles",
            "Noise",
            "Roughen it (Shift: the other way)",
        ),
        (
            Tool::Paint,
            "paintbrush",
            "Paint",
            "Paint a layer's texture",
        ),
    ];
    let t = Tokens::get(ui.ctx());
    let selected = TOOLS.iter().position(|(tool, ..)| *tool == s.tool);
    let mut picked = None;
    let gap = 4.0;
    let w = ((ui.available_width() - gap * 4.0) / 5.0).clamp(40.0, 72.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let total = w * 5.0 + gap * 4.0;
        ui.add_space(((ui.available_width() - total) * 0.5).max(0.0));
        for (i, (_, icon, name, tip)) in TOOLS.iter().enumerate() {
            let on = selected == Some(i);
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 40.0), egui::Sense::click());
            let fill = if on {
                t.accent.gamma_multiply(0.3)
            } else if resp.hovered() {
                t.hover
            } else {
                t.field
            };
            ui.painter().rect_filled(rect, t.radius_sm, fill);
            if on {
                ui.painter().rect_stroke(
                    rect,
                    t.radius_sm,
                    egui::Stroke::new(1.0, t.accent),
                    egui::StrokeKind::Inside,
                );
            }
            let tint = if on { t.text } else { t.icon };
            crate::icons::paint(
                ui,
                egui::Rect::from_center_size(
                    rect.center() - egui::vec2(0.0, 7.0),
                    egui::vec2(16.0, 16.0),
                ),
                icon,
                16.0,
                tint,
            );
            ui.painter().text(
                rect.center() + egui::vec2(0.0, 11.0),
                egui::Align2::CENTER_CENTER,
                *name,
                egui::FontId::proportional(11.0),
                if on { t.text } else { t.text_dim },
            );
            resp.widget_info(|| {
                egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, *tip)
            });
            if resp.on_hover_text(*tip).clicked() {
                picked = Some(i);
            }
        }
    });
    if let Some(i) = picked {
        s.tool = if selected == Some(i) {
            Tool::None
        } else {
            TOOLS[i].0
        };
    }
}

fn number_row(
    ui: &mut Ui,
    label: &str,
    tip: &str,
    v: &mut f32,
    range: (f64, f64),
    speed: f64,
) -> bool {
    let mut changed = false;
    inspector::row(ui, label, false, Some(tip), |ui| {
        changed = crate::number::number(
            ui,
            v,
            crate::number::NumberOpts {
                speed,
                range: Some(range),
                decimals: 2,
                ..Default::default()
            },
        )
        .changed();
    });
    changed
}

/// A change to a terrain's data, made once the Inspector's rows are drawn.
type Edit = Box<dyn FnOnce(&mut TerrainData)>;

/// Under a Terrain's fields: the brush, its data (size, resolution, layers), its neighbours
/// and a heightmap to import.
pub fn inspector_ui(ui: &mut Ui, scene: &Scene, e: Entity, ctx: &mut Context) -> Option<Action> {
    let t = Tokens::get(ui.ctx());
    let guid = scene.get_ref::<Terrain>(e)?.data.0.clone();
    ui.add_space(4.0);
    if guid.is_empty() {
        let mut action = None;
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("No terrain data: pick one above, or make one.")
                    .size(11.5)
                    .color(t.text_dim),
            );
            if ui.button("Create Terrain Data").clicked() {
                action = Some(Action::CreateTerrainData(e));
            }
        });
        return action;
    }
    let Some((data, _)) = terrain::get(&guid) else {
        ui.label(RichText::new("Loading…").size(11.5).color(t.text_faint));
        return None;
    };
    let mut s = settings(ui.ctx());
    let before = s.clone();
    tool_bar(ui, &mut s);
    let layers: Vec<terrain::TerrainLayer> =
        data.read().map(|d| d.layers.clone()).unwrap_or_default();
    match s.tool {
        Tool::None => {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Pick a tool, then paint the ground in the Scene view.")
                        .size(11.5)
                        .color(t.text_faint),
                );
            });
        }
        tool => {
            number_row(
                ui,
                "Brush Size",
                "Meters from its middle to its edge",
                &mut s.radius,
                (0.1, 500.0),
                0.1,
            );
            number_row(
                ui,
                "Strength",
                "How fast it works",
                &mut s.strength,
                (0.0, 1.0),
                0.005,
            );
            number_row(
                ui,
                "Falloff",
                "0: hard edged; 1: fading from its middle",
                &mut s.falloff,
                (0.0, 1.0),
                0.005,
            );
            match tool {
                Tool::Flatten => {
                    number_row(
                        ui,
                        "Height",
                        "The height it levels to, in the world (Ctrl+click in the Scene view takes it)",
                        &mut s.height,
                        (-1e5, 1e5),
                        0.05,
                    );
                }
                Tool::Noise => {
                    number_row(
                        ui,
                        "Scale",
                        "Its features' size in meters",
                        &mut s.scale,
                        (0.1, 1000.0),
                        0.1,
                    );
                }
                Tool::Paint => {
                    s.layer = s.layer.min(layers.len().saturating_sub(1));
                    inspector::row(ui, "Layer", false, Some("The layer it paints"), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (i, l) in layers.iter().enumerate() {
                                let c = l.color;
                                let swatch = Color32::from_rgb(
                                    (c.r.clamp(0.0, 1.0) * 255.0) as u8,
                                    (c.g.clamp(0.0, 1.0) * 255.0) as u8,
                                    (c.b.clamp(0.0, 1.0) * 255.0) as u8,
                                );
                                let text = RichText::new(format!("■ {}", l.name))
                                    .color(if i == s.layer { t.text } else { t.text_dim });
                                let r = ui.selectable_label(i == s.layer, text);
                                ui.painter().rect_filled(
                                    egui::Rect::from_min_size(
                                        r.rect.left_center() + egui::vec2(4.0, -4.0),
                                        egui::vec2(8.0, 8.0),
                                    ),
                                    1.0,
                                    swatch,
                                );
                                if r.clicked() {
                                    s.layer = i;
                                }
                            }
                        });
                    });
                }
                _ => {}
            }
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(
                        "Paint in the Scene view: it reaches across the terrains beside this one.",
                    )
                    .size(11.0)
                    .color(t.text_faint),
                );
            });
        }
    }
    if s != before {
        set_settings(ui.ctx(), s);
    }
    // Its data: what every terrain using it shares.
    ui.add_space(6.0);
    ui.label(RichText::new("Terrain Data").font(crate::theme::semibold(12.0)));
    let (mut size, mut resolution, mut blend, mut cliffs) = match data.read() {
        Ok(d) => (d.size, d.resolution, d.height_blend, d.cliffs),
        Err(_) => return None,
    };
    let mut edit: Option<Edit> = None;
    let mut size_changed = false;
    inspector::row(
        ui,
        "Size",
        false,
        Some("Meters along x and z, and the height white is in a heightmap"),
        |ui| {
            ui.columns(3, |c| {
                for (i, v) in [&mut size.x, &mut size.y, &mut size.z]
                    .into_iter()
                    .enumerate()
                {
                    size_changed |= crate::number::number(
                        &mut c[i],
                        v,
                        crate::number::NumberOpts {
                            speed: 0.1,
                            range: Some((0.1, 1e5)),
                            decimals: 2,
                            ..Default::default()
                        },
                    )
                    .changed();
                }
            });
        },
    );
    if size_changed {
        edit = Some(Box::new(move |d| d.size = size.max(Vec3::splat(0.1))));
    }
    let mut picked = None;
    inspector::row(
        ui,
        "Resolution",
        false,
        Some("Heights along each side (more: finer, heavier)"),
        |ui| {
            egui::ComboBox::from_id_salt(("terrain-res", e))
                .width(ui.available_width())
                .selected_text(format!("{resolution} × {resolution}"))
                .show_ui(ui, |ui| {
                    for r in RESOLUTIONS {
                        if ui
                            .selectable_label(r == resolution, format!("{r} × {r}"))
                            .clicked()
                            && r != resolution
                        {
                            picked = Some(r);
                        }
                    }
                });
        },
    );
    if let Some(r) = picked {
        resolution = r;
        edit = Some(Box::new(move |d| *d = d.resized(resolution)));
    }
    if number_row(
        ui,
        "Height Blend",
        "How much layers meet by their pictures' brightness (0: by their shares)",
        &mut blend,
        (0.0, 1.0),
        0.005,
    ) {
        edit = Some(Box::new(move |d| d.height_blend = blend));
    }
    if number_row(
        ui,
        "Cliffs",
        "How much steep slopes take their pictures from the side",
        &mut cliffs,
        (0.0, 1.0),
        0.005,
    ) {
        edit = Some(Box::new(move |d| d.cliffs = cliffs));
    }
    // The layers.
    let mut new_layers = layers.clone();
    let mut remove = None;
    for (i, l) in new_layers.iter_mut().enumerate() {
        ui.push_id(("terrain-layer", i), |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Layer {}", i + 1))
                        .size(11.5)
                        .color(t.text_dim),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if i > 0
                        && crate::icons::small_button(ui, "trash-2", "Remove this layer").clicked()
                    {
                        remove = Some(i);
                    }
                });
            });
            inspector::row(ui, "Name", false, None, |ui| {
                ui.add(egui::TextEdit::singleline(&mut l.name).desired_width(f32::INFINITY));
            });
            inspector::row(ui, "Texture", false, None, |ui| {
                let (_, a) = inspector::asset_picker(
                    ui,
                    ui.id().with("tex"),
                    &mut l.texture.0,
                    Kind::Texture,
                    ctx,
                );
                if a.is_some() {
                    ctx.pending = a;
                }
            });
            inspector::row(ui, "Color", false, Some("Tints its picture"), |ui| {
                let mut rgb = [l.color.r, l.color.g, l.color.b];
                if crate::color_field::rgb(ui, &mut rgb) {
                    l.color = Color::rgb(rgb[0], rgb[1], rgb[2]);
                }
            });
            number_row(
                ui,
                "Tile Size",
                "Meters its picture spans before it repeats",
                &mut l.tile_size,
                (0.01, 1e4),
                0.05,
            );
            number_row(ui, "Smoothness", "", &mut l.smoothness, (0.0, 1.0), 0.005);
        });
    }
    if let Some(i) = remove {
        new_layers.remove(i);
    }
    if new_layers.len() < MAX_LAYERS {
        ui.add_space(4.0);
        ui.vertical_centered(|ui| {
            if ui.button("Add Layer").clicked() {
                new_layers.push(terrain::TerrainLayer {
                    name: format!("Layer {}", new_layers.len() + 1),
                    color: Color::rgb(0.5, 0.45, 0.4),
                    ..Default::default()
                });
            }
        });
    }
    if new_layers != layers {
        let removed = remove;
        edit = Some(Box::new(move |d| {
            if let Some(i) = removed {
                remove_layer(d, i);
            }
            d.layers = new_layers;
        }));
    }
    if let Some(f) = edit {
        note(ui.ctx(), ctx.db, &guid);
        terrain::edit(&guid, f);
    }
    // Neighbours and heightmaps.
    ui.add_space(6.0);
    ui.label(RichText::new("Neighbours").font(crate::theme::semibold(12.0)));
    let set = TerrainSet::of(scene);
    let me = set.tiles.iter().find(|t| t.entity == e);
    let mut action = None;
    if let Some(me) = me {
        let free = |dx: i32, dz: i32| {
            let c = me.origin
                + Vec3::new(
                    (dx as f32 + 0.5) * me.size.x,
                    0.0,
                    (dz as f32 + 0.5) * me.size.z,
                );
            set.tile_at(c.x, c.z).is_none()
        };
        ui.vertical_centered(|ui| {
            ui.horizontal(|ui| {
                let w = 4.0 * 64.0 + 3.0 * ui.spacing().item_spacing.x;
                ui.add_space(((ui.available_width() - w) * 0.5).max(0.0));
                for (label, dx, dz, tip) in [
                    ("West", -1, 0, "A terrain on its −x side"),
                    ("East", 1, 0, "A terrain on its +x side"),
                    ("South", 0, -1, "A terrain on its −z side"),
                    ("North", 0, 1, "A terrain on its +z side"),
                ] {
                    let b = ui.add_enabled(
                        free(dx, dz),
                        egui::Button::new(label).min_size(egui::vec2(64.0, 0.0)),
                    );
                    if b.on_hover_text(format!("{tip}: its edge continues this one's"))
                        .clicked()
                    {
                        action = Some(Action::TerrainNeighbour(e, dx, dz));
                    }
                }
            });
        });
    }
    ui.add_space(4.0);
    ui.vertical_centered(|ui| {
        if ui
            .button("Import Heightmap…")
            .on_hover_text("Its heights from a picture (16-bit PNG, EXR, RAW…): black at the terrain's height, white Size y above")
            .clicked()
        {
            action = Some(Action::ImportHeightmap(e));
        }
    });
    action
}

/// Its splat map without layer `i`: its share to the first layer, the ones after it moved
/// down a place.
fn remove_layer(d: &mut TerrainData, i: usize) {
    if i == 0 || i >= MAX_LAYERS {
        return;
    }
    for t in &mut d.splat {
        let gone = t[i];
        for k in i..MAX_LAYERS - 1 {
            t[k] = t[k + 1];
        }
        t[MAX_LAYERS - 1] = 0;
        t[0] = t[0].saturating_add(gone);
    }
}

/// Where a new terrain's data goes: `Assets/Terrains/<name>.uterrain`, numbered if taken.
pub fn new_data_path(root: &Path, name: &str) -> PathBuf {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let clean = if clean.is_empty() {
        "Terrain".to_owned()
    } else {
        clean
    };
    let dir = root.join("Terrains");
    let mut path = dir.join(format!("{clean}.uterrain"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{clean} {n}.uterrain"));
        n += 1;
    }
    path
}

/// New ground: 128 m across, 129 heights a side, flat, grass.
pub fn default_data() -> TerrainData {
    TerrainData::new(129, Vec3::new(128.0, 40.0, 128.0), 256)
}

/// Writes `data` to a new file named after `name` and points the entity's Terrain at it.
pub fn create_data(
    root: &Path,
    scene: &mut Scene,
    e: Entity,
    data: TerrainData,
) -> Result<String, String> {
    let path = new_data_path(root, &scene.name(e));
    let guid = umbara_assets::write_new_asset(&path, data.to_bytes())?;
    let mut t = scene.get::<Terrain>(e).unwrap_or_default();
    t.data = TerrainDataRef::new(guid.clone());
    scene.insert(e, t);
    terrain::provide(&guid, data);
    Ok(guid)
}

/// A terrain beside `e` (`dx`, `dz`: which side) of its size, resolution and layers, whose
/// ground carries on from `e`'s edge; returns it.
pub fn neighbour(
    root: &Path,
    scene: &mut Scene,
    e: Entity,
    dx: i32,
    dz: i32,
) -> Result<Entity, String> {
    let guid = scene
        .get::<Terrain>(e)
        .map(|t| t.data.0)
        .unwrap_or_default();
    let src = terrain::snapshot(&guid).ok_or("its terrain data isn't loaded")?;
    let r = src.resolution as usize;
    let s = src.splat_resolution as usize;
    let mut d = TerrainData::new(src.resolution, src.size, src.splat_resolution);
    d.layers.clone_from(&src.layers);
    d.height_blend = src.height_blend;
    d.cliffs = src.cliffs;
    // Each line across takes the height (and paint) of the edge of `e` it meets.
    let from = |n: usize, x: usize, z: usize| -> (usize, usize) {
        match (dx, dz) {
            (1, _) => (n - 1, z),
            (-1, _) => (0, z),
            (_, 1) => (x, n - 1),
            _ => (x, 0),
        }
    };
    for z in 0..r {
        for x in 0..r {
            let (sx, sz) = from(r, x, z);
            d.heights[z * r + x] = src.heights[sz * r + sx];
        }
    }
    for z in 0..s {
        for x in 0..s {
            let (sx, sz) = from(s, x, z);
            d.splat[z * s + x] = src.splat[sz * s + sx];
        }
    }
    let parent = scene.parent(e);
    let at = scene.transform(e).position
        + Vec3::new(dx as f32 * src.size.x, 0.0, dz as f32 * src.size.z);
    let base = scene.name(e);
    let base =
        base.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ' || c == ',' || c == '-');
    let world = scene.global_matrix(e).w_axis.truncate()
        + Vec3::new(dx as f32 * src.size.x, 0.0, dz as f32 * src.size.z);
    let gx = (world.x / src.size.x).round() as i32;
    let gz = (world.z / src.size.z).round() as i32;
    let base = if base.is_empty() { "Terrain" } else { base };
    let n = scene.spawn(&format!("{base} {gx},{gz}"), parent);
    scene.set_transform(n, Transform::from_position(at));
    let mut t = scene.get::<Terrain>(e).unwrap_or_default();
    t.data = TerrainDataRef::default();
    scene.insert(n, t);
    scene.set_layer(n, scene.layer(e));
    create_data(root, scene, n, d)?;
    Ok(n)
}

/// A heightmap's brightness (0 to 1) and size: a picture (16-bit ones keep their precision),
/// or RAW 16-bit little-endian heights of a square.
pub fn read_heightmap(path: &Path) -> Result<(Vec<f32>, usize, usize), String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "raw" || ext == "r16" {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let n = bytes.len() / 2;
        let side = (n as f64).sqrt().round() as usize;
        if side < 2 || side * side != n {
            return Err(format!(
                "{}: not a square of 16-bit heights",
                path.display()
            ));
        }
        let v = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(u16::from_le_bytes(*b)) / 65535.0)
            .collect();
        return Ok((v, side, side));
    }
    let img = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let g = img.to_luma32f();
    let (w, h) = (g.width() as usize, g.height() as usize);
    Ok((g.into_raw(), w, h))
}

/// `e`'s heights from a heightmap, its edges then met with its neighbours'.
pub fn import_heightmap(scene: &Scene, e: Entity, path: &Path) -> Result<String, String> {
    let guid = scene
        .get::<Terrain>(e)
        .map(|t| t.data.0)
        .unwrap_or_default();
    let (pixels, w, h) = read_heightmap(path)?;
    if !terrain::edit(&guid, |d| d.set_heightmap(&pixels, w, h)) {
        return Err("its terrain data isn't loaded".into());
    }
    let set = TerrainSet::of(scene);
    if let Some(i) = set.tiles.iter().position(|t| t.entity == e) {
        set.stitch(&[i]);
    }
    terrain::touch(&guid);
    Ok(guid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A neighbour's ground carries on from the edge it meets, on each side.
    #[test]
    fn neighbours_carry_on_from_the_edge() {
        let root =
            std::env::temp_dir().join(format!("umbara-terrain-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut scene = Scene::new("t");
        let e = scene.spawn("Terrain", None);
        scene.insert(e, Terrain::default());
        let mut d = TerrainData::new(9, Vec3::new(8.0, 10.0, 8.0), 4);
        for z in 0..9 {
            for x in 0..9 {
                d.heights[z * 9 + x] = x as f32 + 10.0 * z as f32;
            }
        }
        let Ok(_) = create_data(&root, &mut scene, e, d) else {
            unreachable!()
        };
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let n = neighbour(&root, &mut scene, e, dx, dz);
            let Ok(n) = n else {
                unreachable!("{:?}", n.err())
            };
            let p = scene.transform(n).position;
            assert_eq!(p, Vec3::new(dx as f32 * 8.0, 0.0, dz as f32 * 8.0));
            let set = TerrainSet::of(&scene);
            // Along the shared edge, both sides agree.
            for i in 0..=8 {
                let k = i as f32;
                let (x, z) = match (dx, dz) {
                    (1, _) => (8.0, k),
                    (-1, _) => (0.0, k),
                    (_, 1) => (k, 8.0),
                    _ => (k, 0.0),
                };
                let a = set.tiles[0]
                    .data
                    .read()
                    .map(|d| d.sample(Vec2::new(x, z)))
                    .unwrap_or(-1.0);
                let other = set.tiles.iter().find(|t| t.entity == n).map(|t| {
                    t.data
                        .read()
                        .map(|d| d.sample(Vec2::new(x - p.x, z - p.z)))
                        .unwrap_or(-2.0)
                });
                assert_eq!(Some(a), other, "{dx},{dz} at {i}");
            }
        }
        assert!(scene.find("Terrain 0,-1").is_some());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A brush stroke is written to the terrain's file when the pointer is let go, and undo
    /// puts the file back.
    #[test]
    fn strokes_are_saved_and_undone() {
        let root = std::env::temp_dir().join(format!("umbara-terrain-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut scene = Scene::new("t");
        let e = scene.spawn("Ground", None);
        scene.insert(e, Terrain::default());
        let d = TerrainData::new(9, Vec3::new(8.0, 10.0, 8.0), 4);
        let Ok(guid) = create_data(&root, &mut scene, e, d) else {
            unreachable!()
        };
        let (db, _) = AssetDb::open(&root);
        let Some(path) = db.path(&guid).map(Path::to_owned) else {
            unreachable!()
        };
        let saved = std::fs::read(&path).ok();
        let ctx = egui::Context::default();
        let mut history = History::default();
        note(&ctx, &db, &guid);
        TerrainSet::of(&scene).apply(&Brush {
            center: Vec2::new(4.0, 4.0),
            radius: 3.0,
            falloff: 0.0,
            op: BrushOp::Raise(1.5),
        });
        assert!(unsaved(&ctx));
        assert!(flush(&ctx, &db, &mut history).is_empty());
        assert!(!unsaved(&ctx));
        let read = |p: &Path| {
            std::fs::read(p)
                .ok()
                .and_then(|b| TerrainData::from_bytes(&b).ok())
                .map(|d| d.sample(Vec2::new(4.0, 4.0)))
        };
        assert_eq!(read(&path), Some(1.5));
        assert!(history.commit(&scene, &[]));
        assert!(history.undo(&mut scene).is_some());
        assert_eq!(std::fs::read(&path).ok(), saved);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A RAW heightmap: a square of 16-bit heights.
    #[test]
    fn raw_heightmaps_are_read() {
        let path = std::env::temp_dir().join(format!("umbara-heights-{}.r16", std::process::id()));
        let v: Vec<u8> = [0u16, 65535, 32768, 0]
            .iter()
            .flat_map(|h| h.to_le_bytes())
            .collect();
        let _ = std::fs::write(&path, v);
        let Ok((px, w, h)) = read_heightmap(&path) else {
            unreachable!()
        };
        assert_eq!((w, h), (2, 2));
        assert_eq!(px[1], 1.0);
        assert!((px[2] - 0.5).abs() < 1e-3);
        let _ = std::fs::remove_file(&path);
    }
}
