//! The preview under the Inspector, for the asset selected in the Project panel: models,
//! materials (on a sphere) and prefabs drawn by the renderer and turned by dragging, images,
//! audio clips (their waveform, played on their own) and scripts (their first lines).

use std::path::Path;

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use glam::{Quat, Vec3};
use umbara_assets::{AssetKind, ImageData, ModelData};
use umbara_scene::components::{
    Camera, Collider, ColliderShape, Color, Light, LightKind, MaterialRef, MeshRef, MeshRenderer,
    PhysicsMaterialRef, Skin, SkinRef, Transform,
};
use umbara_scene::{Entity, Scene};

use crate::icons;
use crate::theme::{self, Tokens};
use crate::viewport::{Assets, Gpu};

/// The preview's height, header included.
pub const HEIGHT: f32 = 250.0;
const HEADER: f32 = 26.0;

/// What a picture of an asset needs, made: done, waiting for imports, or never (why).
pub enum Made<T> {
    Done(T),
    Waiting,
    Never(&'static str),
}

impl<T> Made<T> {
    /// What was made, if it's done.
    pub fn done(self) -> Option<T> {
        match self {
            Made::Done(t) => Some(t),
            _ => None,
        }
    }
}

/// Whether an asset of this kind has a preview.
pub fn previewable(kind: AssetKind) -> bool {
    matches!(
        kind,
        AssetKind::Texture
            | AssetKind::Model
            | AssetKind::Material
            | AssetKind::Prefab
            | AssetKind::Audio
            | AssetKind::Script
            | AssetKind::Font
            | AssetKind::Data
    )
}

/// What the preview shows, kept while the same asset stays selected.
#[derive(Default)]
pub struct Preview {
    guid: String,
    /// When the asset's file (or its import settings) last changed, as shown.
    modified: Option<std::time::SystemTime>,
    /// Folded to its header.
    pub folded: bool,
    /// The orbit: degrees around and above, and how far (1: framed).
    yaw: f32,
    pitch: f32,
    zoom: f32,
    image: Option<(egui::TextureHandle, [u32; 2])>,
    /// Drawn into the Shader Graph editor's texture, not the Inspector's.
    graph: bool,
    /// The image as read, and the channel shown of it (0: colour and alpha; 1 to 4: red,
    /// green, blue or alpha alone, in grey).
    image_source: Option<egui::ColorImage>,
    channel: u8,
    wave: Option<Result<umbara_audio::Waveform, String>>,
    player: Option<umbara_audio::ClipPreview>,
    error: Option<String>,
    text: Option<String>,
}

impl Preview {
    /// Forgets what it showed when another asset is selected (and stops a clip playing), or
    /// when the asset changed (`modified`: imported again, edited): it's read again.
    fn select(&mut self, guid: &str, modified: Option<std::time::SystemTime>) {
        if self.guid == guid && self.modified != modified {
            self.modified = modified;
            self.image = None;
            self.image_source = None;
            self.wave = None;
            self.text = None;
            self.error = None;
        }
        if self.guid != guid {
            let folded = self.folded;
            let player = self.player.take();
            *self = Preview {
                guid: guid.to_owned(),
                modified,
                folded,
                yaw: 35.0,
                pitch: 20.0,
                zoom: 1.0,
                player,
                ..Default::default()
            };
            if let Some(p) = &mut self.player {
                p.stop();
            }
        }
    }

    /// The Shader Graph editor's preview: a sphere, turned and zoomed like a material's.
    pub fn for_graph() -> Self {
        Preview {
            yaw: 35.0,
            pitch: 20.0,
            zoom: 1.0,
            graph: true,
            ..Default::default()
        }
    }

    /// A sphere with `material` (a `.umat`'s GUID, or a generated material's name) in `ui`'s
    /// whole area, turned by dragging.
    pub fn sphere_ui(
        &mut self,
        ui: &mut Ui,
        assets: &mut Assets,
        gpu: Option<&mut Gpu>,
        material: &str,
    ) {
        self.scene_ui(ui, assets, gpu, Some(0.5), |scene| {
            let e = scene.spawn("Sphere", None);
            scene.insert(
                e,
                MeshRenderer {
                    mesh: MeshRef::new("builtin:sphere"),
                    material: MaterialRef::new(material),
                    color: Color::rgb(1.0, 1.0, 1.0),
                    ..Default::default()
                },
            );
            Made::Done(())
        });
    }

    /// Stops what plays (the Inspector shows something else).
    pub fn stop(&mut self) {
        if let Some(p) = &mut self.player {
            p.stop();
        }
    }

    /// The preview of `path` (`guid`, a `kind` that [`previewable`]) in `ui`'s whole area.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        guid: &str,
        assets: &mut Assets,
        gpu: Option<&mut Gpu>,
        prefab: Option<&umbara_scene::prefab::Prefab>,
    ) {
        self.select(guid, assets.db.get(guid).and_then(|a| a.modified));
        let t = Tokens::get(ui.ctx());
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0.0, t.panel);
        let header = Rect::from_min_size(area.min, vec2(area.width(), HEADER));
        ui.painter().hline(
            area.x_range(),
            area.top() + 0.5,
            Stroke::new(1.0, t.separator),
        );
        let resp = ui.interact(header, ui.id().with("preview-header"), Sense::click());
        let icon = if self.folded {
            "chevron-right"
        } else {
            "chevron-down"
        };
        icons::paint(
            ui,
            Rect::from_center_size(
                pos2(header.left() + 14.0, header.center().y),
                vec2(12.0, 12.0),
            ),
            icon,
            12.0,
            t.text_dim,
        );
        ui.painter().text(
            pos2(header.left() + 26.0, header.center().y),
            egui::Align2::LEFT_CENTER,
            "Preview",
            theme::semibold(12.0),
            t.text,
        );
        if resp.clicked() {
            self.folded = !self.folded;
        }
        if self.folded {
            return;
        }
        let body = Rect::from_min_max(pos2(area.left(), header.bottom()), area.max).shrink(6.0);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(body));
        ui.set_clip_rect(body);
        match AssetKind::of(path) {
            AssetKind::Texture => self.image_ui(ui, guid, assets),
            AssetKind::Audio => self.audio_ui(ui, guid, assets),
            AssetKind::Script | AssetKind::Data => self.text_ui(ui, path),
            AssetKind::Font => font_ui(ui, guid, assets),
            AssetKind::Model => {
                let model = assets.cache.model_for_drawing(assets.db, guid);
                // Read, and failed: it won't come.
                let failed = model.is_none() && assets.cache.has_model(guid);
                self.scene_ui(ui, assets, gpu, None, |scene| {
                    let Some(model) = model else {
                        return if failed {
                            Made::Never("The model couldn't be imported")
                        } else {
                            Made::Waiting
                        };
                    };
                    let root = scene.spawn("Model", None);
                    spawn_model(scene, guid, &model, root, false);
                    Made::Done(())
                });
            }
            // The sphere alone, without the sky behind it.
            AssetKind::Material => self.scene_ui(ui, assets, gpu, Some(0.5), |scene| {
                let e = scene.spawn("Sphere", None);
                scene.insert(
                    e,
                    MeshRenderer {
                        mesh: MeshRef::new("builtin:sphere"),
                        material: MaterialRef::new(guid),
                        color: Color::rgb(1.0, 1.0, 1.0),
                        ..Default::default()
                    },
                );
                Made::Done(())
            }),
            AssetKind::Prefab => self.scene_ui(ui, assets, gpu, None, |scene| {
                let placed =
                    prefab.and_then(|p| umbara_scene::prefab::instantiate(scene, p, None, None));
                match placed {
                    Some(_) => Made::Done(()),
                    None => Made::Never("The prefab can't be read"),
                }
            }),
            _ => {}
        }
    }

    fn image_ui(&mut self, ui: &mut Ui, guid: &str, assets: &mut Assets) {
        if self.image_source.is_none()
            && let Some(img) = assets.cache.image(assets.db, guid)
        {
            self.image_source = Some(color_image(&img));
            self.image = None;
        }
        // Which channel: a row of buttons over the picture.
        let t = Tokens::get(ui.ctx());
        let full = ui.max_rect();
        let bar = Rect::from_min_size(full.min, vec2(full.width(), 22.0));
        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bar)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        bar_ui.spacing_mut().item_spacing.x = 2.0;
        for (i, (label, tip)) in [
            ("RGB", "Colour, over a checkerboard where it's see-through"),
            ("R", "Red alone, in grey"),
            ("G", "Green alone, in grey"),
            ("B", "Blue alone, in grey"),
            ("A", "Alpha alone, in grey (white: opaque)"),
        ]
        .into_iter()
        .enumerate()
        {
            let on = usize::from(self.channel) == i;
            let text = RichText::new(label)
                .size(11.0)
                .color(if on { t.text } else { t.text_dim });
            if bar_ui
                .add(egui::Button::selectable(on, text).min_size(vec2(26.0, 18.0)))
                .on_hover_text(tip)
                .clicked()
                && !on
            {
                self.channel = i as u8;
                self.image = None;
            }
        }
        if self.image.is_none()
            && let Some(src) = &self.image_source
        {
            let shown = channel_image(src, self.channel);
            let size = [src.size[0] as u32, src.size[1] as u32];
            self.image = Some((
                ui.ctx().load_texture(
                    format!("preview:{guid}"),
                    shown,
                    egui::TextureOptions::LINEAR,
                ),
                size,
            ));
        }
        let area = Rect::from_min_max(pos2(full.left(), bar.bottom() + 4.0), full.max);
        let Some((tex, [w, h])) = &self.image else {
            waiting(ui, area);
            return;
        };
        let scale = (area.width() / *w as f32)
            .min(area.height() / *h as f32)
            .min(8.0);
        let rect = Rect::from_center_size(area.center(), vec2(*w as f32, *h as f32) * scale);
        checker(ui, rect);
        ui.painter().image(
            tex.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    fn audio_ui(&mut self, ui: &mut Ui, guid: &str, assets: &mut Assets) {
        let t = Tokens::get(ui.ctx());
        let area = ui.max_rect();
        let bytes = assets.cache.audio(assets.db, guid);
        // A synth that plays recorded clips finds them in the project.
        let (db, cache) = (assets.db, &mut *assets.cache);
        let mut clips = |g: &str| cache.audio(db, g);
        if self.wave.is_none() {
            self.wave = Some(match &bytes {
                Some(b) => umbara_audio::waveform_with(b, 256, &mut clips),
                None => Err("the clip can't be read".to_owned()),
            });
        }
        let wave = match &self.wave {
            Some(Ok(w)) => w.clone(),
            Some(Err(e)) => {
                message(ui, area, e);
                return;
            }
            None => return,
        };
        // A bar: play or stop, the length and rate.
        let bar = Rect::from_min_size(area.min, vec2(area.width(), 24.0));
        let playing = self
            .player
            .as_ref()
            .and_then(umbara_audio::ClipPreview::position);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bar)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let label = if playing.is_some() { "Stop" } else { "Play" };
        if child.button(label).clicked() {
            if playing.is_some() {
                self.stop();
            } else if let Some(b) = &bytes {
                let player = self.player.get_or_insert_with(Default::default);
                self.error = player.play_with(b, &mut clips).err();
            }
        }
        child.label(
            RichText::new(format!("{:.2} s · {} Hz", wave.seconds, wave.sample_rate))
                .size(11.5)
                .color(t.text_faint),
        );
        if let Some(e) = &self.error {
            child.label(RichText::new(e).size(11.5).color(t.danger));
        }
        // The waveform, mirrored around its middle, and the playhead.
        let plot = Rect::from_min_max(pos2(area.left(), bar.bottom() + 6.0), area.max);
        ui.painter().rect_filled(plot, 4.0, t.field);
        let n = wave.peaks.len().max(1) as f32;
        let mid = plot.center().y;
        for (i, p) in wave.peaks.iter().enumerate() {
            let x = plot.left() + (i as f32 + 0.5) / n * plot.width();
            let h = (p * plot.height() * 0.48).max(0.5);
            ui.painter().line_segment(
                [pos2(x, mid - h), pos2(x, mid + h)],
                Stroke::new((plot.width() / n).max(1.0), t.accent.gamma_multiply(0.8)),
            );
        }
        if let Some(at) = playing {
            let x = plot.left() + (at / wave.seconds.max(1e-6)) as f32 * plot.width();
            ui.painter()
                .vline(x, plot.y_range(), Stroke::new(1.5, t.text));
            ui.ctx().request_repaint();
        }
    }

    fn text_ui(&mut self, ui: &mut Ui, path: &Path) {
        let t = Tokens::get(ui.ctx());
        let text = self.text.get_or_insert_with(|| {
            std::fs::read_to_string(path)
                .map(|s| s.lines().take(500).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default()
        });
        let font = egui::FontId::monospace(11.5);
        // Scripts coloured as the code editor colours them, with their lines' numbers.
        let script = AssetKind::of(path) == AssetKind::Script;
        let dark = ui.visuals().dark_mode;
        egui::ScrollArea::both()
            .id_salt("preview-text")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    if script {
                        let lines = text.lines().count().max(1);
                        let numbers: String = (1..=lines)
                            .map(|n| format!("{n:>3}"))
                            .collect::<Vec<_>>()
                            .join("\n");
                        ui.add(
                            egui::Label::new(
                                RichText::new(numbers)
                                    .font(font.clone())
                                    .color(t.text_faint),
                            )
                            .selectable(false),
                        );
                        ui.add_space(6.0);
                    }
                    // Code keeps its lines: scrolled sideways, not wrapped.
                    let label = if script {
                        egui::Label::new(crate::code_view::layout(text, font, t.text, dark))
                    } else {
                        egui::Label::new(RichText::new(text.as_str()).font(font).color(t.text_dim))
                    };
                    ui.add(label.extend());
                });
            });
    }

    /// A small scene drawn by the renderer: what `fill` puts in it, lit by a sun and seen by
    /// a camera that frames it, turned by dragging and zoomed with the wheel. With `sphere`
    /// (its radius: a sphere at the centre), only the sphere shows, cut out of the render.
    fn scene_ui(
        &mut self,
        ui: &mut Ui,
        assets: &mut Assets,
        gpu: Option<&mut Gpu>,
        sphere: Option<f32>,
        fill: impl FnOnce(&mut Scene) -> Made<()>,
    ) {
        let area = ui.max_rect();
        let resp = ui.interact(area, ui.id().with("preview-orbit"), Sense::drag());
        if resp.dragged() {
            let d = resp.drag_delta();
            self.yaw -= d.x * 0.5;
            self.pitch = (self.pitch + d.y * 0.5).clamp(-85.0, 85.0);
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.zoom = (self.zoom * (1.0 - scroll * 0.002)).clamp(0.2, 5.0);
            }
        }
        let mut scene = Scene::new("Preview");
        let made = match fill(&mut scene) {
            Made::Done(()) => bounds(&scene, assets),
            Made::Waiting => Made::Waiting,
            Made::Never(why) => Made::Never(why),
        };
        let (center, radius) = match made {
            Made::Done(b) => b,
            Made::Waiting => {
                waiting(ui, area);
                return;
            }
            // Nothing to wait for: no frames asked for.
            Made::Never(why) => {
                message(ui, area, why);
                return;
            }
        };
        // Lit from the camera's upper left, whichever way it turns.
        let turn = Quat::from_rotation_y(self.yaw.to_radians())
            * Quat::from_rotation_x(-self.pitch.to_radians());
        let sun = scene.spawn("Sun", None);
        scene.insert(
            sun,
            Light {
                kind: LightKind::Directional,
                intensity: 1.2,
                ..Default::default()
            },
        );
        scene.set_transform(
            sun,
            Transform {
                rotation: turn * Quat::from_euler(glam::EulerRot::YXZ, 0.6, -0.7, 0.0),
                ..Default::default()
            },
        );
        let fov = 30.0f32;
        let distance = radius / (fov.to_radians() * 0.5).sin() * 0.85 * self.zoom;
        let cam = scene.spawn("Camera", None);
        scene.insert(
            cam,
            Camera {
                field_of_view: fov,
                near: (distance - radius * 2.0).max(distance * 0.001),
                // Far enough for the ground grid around it.
                far: distance + radius * 4.0 + 100.0,
                ..Default::default()
            },
        );
        scene.set_transform(
            cam,
            Transform {
                position: center + turn * Vec3::new(0.0, 0.0, distance),
                rotation: turn,
                ..Default::default()
            },
        );
        let ppp = ui.ctx().pixels_per_point();
        let px = [
            (area.width() * ppp).round().max(1.0) as u32,
            (area.height() * ppp).round().max(1.0) as u32,
        ];
        // Models and prefabs stand on a grey grid at 0; a material's sphere floats alone.
        let Some(gpu) = gpu else {
            message(ui, area, "No GPU to draw it with");
            return;
        };
        let drawn = if self.graph {
            gpu.graph_preview(&scene, assets, px)
        } else {
            gpu.preview(&scene, assets, px, sphere.is_none())
        };
        match drawn {
            Some(tex) => match sphere {
                Some(r) => {
                    let on_screen = disc_fraction(r, distance, fov) * area.height() * 0.5;
                    paint_disc(ui.painter(), tex, area, area.center(), on_screen);
                }
                None => {
                    ui.painter().image(
                        tex,
                        area,
                        Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            },
            None => message(ui, area, "It can't be drawn"),
        }
    }
}

/// How far the material thumbnails' camera is from the sphere (of radius 0.5), and its field
/// of view (degrees).
const THUMB_DISTANCE: f32 = 0.5 / 0.258_819 * 1.08;
const THUMB_FOV: f32 = 30.0;

/// How much of a picture's half height a sphere of `radius` at `distance` from a perspective
/// camera fills (its outline's radius over the half height), seen straight on.
pub fn disc_fraction(radius: f32, distance: f32, fov: f32) -> f32 {
    let angle = (radius / distance.max(radius * 1.0001)).asin();
    angle.tan() / (fov.to_radians() * 0.5).tan()
}

/// The same for material thumbnails ([`material_scene`]).
pub fn thumbnail_disc() -> f32 {
    disc_fraction(0.5, THUMB_DISTANCE, THUMB_FOV)
}

/// Paints the disc of `radius` points around `center` out of `tex` (drawn over `rect`): a
/// render's sphere without what's behind it, its edge faded over a point so it isn't jagged.
pub fn paint_disc(
    painter: &egui::Painter,
    tex: egui::TextureId,
    rect: Rect,
    center: Pos2,
    radius: f32,
) {
    let mut mesh = egui::Mesh::with_texture(tex);
    let uv = |p: Pos2| {
        pos2(
            (p.x - rect.left()) / rect.width(),
            (p.y - rect.top()) / rect.height(),
        )
    };
    // A little inside the outline: the built-in sphere's facets cut in between its vertices
    // (by 1 − cos(π/24) ≈ 0.9 %), and its edge pixels blend with the sky.
    let radius = radius * 0.985;
    let n = 64u32;
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: uv(center),
        color: Color32::WHITE,
    });
    let feather = 0.75;
    for i in 0..n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        let dir = vec2(a.cos(), a.sin());
        for (r, color) in [
            (radius - feather, Color32::WHITE),
            (radius + feather, Color32::TRANSPARENT),
        ] {
            let p = center + dir * r.max(0.0);
            mesh.vertices.push(egui::epaint::Vertex {
                pos: p,
                uv: uv(p),
                color,
            });
        }
    }
    for i in 0..n {
        let (inner, outer) = (1 + 2 * i, 2 + 2 * i);
        let (next_inner, next_outer) = (1 + 2 * ((i + 1) % n), 2 + 2 * ((i + 1) % n));
        mesh.add_triangle(0, inner, next_inner);
        mesh.add_triangle(inner, outer, next_outer);
        mesh.add_triangle(inner, next_outer, next_inner);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// A material on a sphere, lit from the upper left and framed by a camera: what material
/// thumbnails show.
pub fn material_scene(material: &str) -> Scene {
    let mut scene = Scene::new("Material");
    let e = scene.spawn("Sphere", None);
    scene.insert(
        e,
        MeshRenderer {
            mesh: MeshRef::new("builtin:sphere"),
            material: MaterialRef::new(material),
            color: Color::rgb(1.0, 1.0, 1.0),
            ..Default::default()
        },
    );
    let sun = scene.spawn("Sun", None);
    scene.insert(
        sun,
        Light {
            kind: LightKind::Directional,
            intensity: 1.2,
            ..Default::default()
        },
    );
    scene.set_transform(
        sun,
        Transform {
            rotation: Quat::from_euler(glam::EulerRot::YXZ, 0.6, -0.7, 0.0),
            ..Default::default()
        },
    );
    let cam = scene.spawn("Camera", None);
    scene.insert(
        cam,
        Camera {
            field_of_view: THUMB_FOV,
            near: 0.5,
            far: 10.0,
            ..Default::default()
        },
    );
    scene.set_transform(
        cam,
        Transform::from_position(Vec3::new(0.0, 0.0, THUMB_DISTANCE)),
    );
    scene
}

/// A model or prefab file in a scene of its own, lit and framed from the upper front: what
/// its thumbnail shows, once it's imported; never, if it has nothing to show (no mesh, an
/// import that failed, a file that can't be read).
pub fn asset_scene(path: &Path, assets: &mut Assets) -> Made<Scene> {
    let Some(guid) = assets.db.guid(path).map(str::to_owned) else {
        return Made::Never("Not an asset");
    };
    let mut scene = Scene::new("Thumbnail");
    match AssetKind::of(path) {
        AssetKind::Model => {
            let Some(model) = assets.cache.model_for_drawing(assets.db, &guid) else {
                return if assets.cache.has_model(&guid) {
                    Made::Never("The model couldn't be imported")
                } else {
                    Made::Waiting
                };
            };
            let root = scene.spawn("Model", None);
            spawn_model(&mut scene, &guid, &model, root, false);
        }
        AssetKind::Prefab => {
            let placed = std::fs::read_to_string(path)
                .ok()
                .and_then(|text| umbara_scene::prefab::Prefab::from_ron(&guid, &text).ok())
                .and_then(|p| umbara_scene::prefab::instantiate(&mut scene, &p, None, None));
            if placed.is_none() {
                return Made::Never("The prefab can't be read");
            }
        }
        _ => return Made::Never("No picture of its kind"),
    }
    let (center, radius) = match bounds(&scene, assets) {
        Made::Done(b) => b,
        Made::Waiting => return Made::Waiting,
        Made::Never(why) => return Made::Never(why),
    };
    let turn =
        Quat::from_rotation_y(35f32.to_radians()) * Quat::from_rotation_x(-20f32.to_radians());
    let sun = scene.spawn("Sun", None);
    scene.insert(
        sun,
        Light {
            kind: LightKind::Directional,
            intensity: 1.2,
            ..Default::default()
        },
    );
    scene.set_transform(
        sun,
        Transform {
            rotation: turn * Quat::from_euler(glam::EulerRot::YXZ, 0.6, -0.7, 0.0),
            ..Default::default()
        },
    );
    let fov = 30.0f32;
    let distance = radius / (fov.to_radians() * 0.5).sin() * 0.95;
    let cam = scene.spawn("Camera", None);
    scene.insert(
        cam,
        Camera {
            field_of_view: fov,
            near: (distance - radius * 2.0).max(distance * 0.001),
            far: distance + radius * 4.0,
            ..Default::default()
        },
    );
    scene.set_transform(
        cam,
        Transform {
            position: center + turn * Vec3::new(0.0, 0.0, distance),
            rotation: turn,
            ..Default::default()
        },
    );
    Made::Done(scene)
}

/// A model as a prefab: what placing it makes (an entity per node, its skeleton, its lights,
/// its first animation), under a top entity named `name`, each entity's id made from its
/// path so it stays the same when the file is edited. A placed model is an instance of it:
/// it follows its file as a prefab's instances follow theirs, keeping what was changed.
pub fn model_prefab(guid: &str, name: &str, model: &ModelData) -> umbara_scene::prefab::Prefab {
    let mut s = Scene::new("model");
    let root = s.spawn(name, None);
    spawn_model(&mut s, guid, model, root, true);
    let (data, _) = umbara_scene::prefab::make(&s, root);
    umbara_scene::prefab::Prefab::new(guid, umbara_scene::prefab::ids_by_path(data))
}

/// When a model's file or its import settings last changed: what its prefab is made from.
pub fn model_modified(path: &Path) -> Option<std::time::SystemTime> {
    let at = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    at(path).max(at(&umbara_assets::meta_path(path)))
}

/// Puts a model's nodes under `root`: an entity per node, its meshes with the model's own
/// materials (a child per mesh when a node has several) and, with `extras`, the lights and
/// cameras the file has (not in previews, which light and frame it themselves).
pub fn spawn_model(scene: &mut Scene, guid: &str, model: &ModelData, root: Entity, extras: bool) {
    let renderer = |i: usize| -> Option<MeshRenderer> {
        model.meshes.get(i)?;
        // The model's own material; white, so nothing tints it.
        Some(MeshRenderer {
            mesh: MeshRef::new(format!("{guid}#m{i}")),
            material: MaterialRef::new(format!("{guid}#mat{i}")),
            color: Color::rgb(1.0, 1.0, 1.0),
            ..Default::default()
        })
    };
    // A skinned mesh's skeleton: its bones by path under `root`, `up` levels above it.
    let skin = |i: usize, node: &umbara_assets::ModelNode, up: u32| -> Option<Skin> {
        if !model.meshes.get(i)?.data.is_skinned() {
            return None;
        }
        let s = node.skin?;
        Some(Skin {
            skin: SkinRef::new(format!("{guid}#s{s}")),
            root_up: up,
            bones: model
                .skins
                .get(s)?
                .joints
                .iter()
                .map(|&j| umbara_runtime::frame::node_path(model, j))
                .collect(),
            ..Default::default()
        })
    };
    // The collider a part of a model the engine saved asks for.
    let collider = |node: &umbara_assets::ModelNode| -> Option<Collider> {
        use umbara_assets::model_file::ColliderKind;
        let c = node.collider.as_ref()?;
        Some(Collider {
            shape: match c.collider {
                ColliderKind::Mesh => ColliderShape::Mesh,
                ColliderKind::Convex => ColliderShape::ConvexHull,
                ColliderKind::Box => ColliderShape::Box,
            },
            fit_to_mesh: true,
            is_trigger: c.trigger,
            material: c
                .physics_material
                .as_deref()
                .map(PhysicsMaterialRef::new)
                .unwrap_or_default(),
            ..Default::default()
        })
    };
    // A mesh with morph targets: its weights as made.
    let shapes = |i: usize| -> Option<umbara_scene::components::BlendShapes> {
        let d = &model.meshes.get(i)?.data;
        d.has_morphs()
            .then(|| umbara_scene::components::BlendShapes {
                weights: d.morph_weights.clone(),
            })
    };
    let mut stack: Vec<(usize, Entity, u32)> =
        model.roots.iter().rev().map(|&n| (n, root, 1)).collect();
    let mut count = 0;
    while let Some((n, parent, depth)) = stack.pop() {
        let Some(node) = model.nodes.get(n) else {
            continue;
        };
        count += 1;
        if count > 10_000 {
            break;
        }
        let e = scene.spawn(&node.name, Some(parent));
        // A part its import settings hide: placed switched off. One saved hidden with a
        // collider is that collider alone: placed on, its renderer off.
        let collider_only = node.hidden && extras && node.collider.is_some();
        if node.hidden && !collider_only {
            scene.set_active(e, false);
        }
        let renderer = |i: usize| {
            renderer(i).map(|mut r| {
                r.enabled &= !collider_only;
                r
            })
        };
        scene.set_transform(
            e,
            Transform {
                position: node.position,
                rotation: node.rotation,
                scale: node.scale,
            },
        );
        match node.meshes.as_slice() {
            [one] => {
                if let Some(r) = renderer(*one) {
                    scene.insert(e, r);
                }
                if let Some(b) = shapes(*one) {
                    scene.insert(e, b);
                }
                if let Some(s) = skin(*one, node, depth) {
                    scene.insert(e, s);
                }
                if extras && let Some(c) = collider(node) {
                    scene.insert(e, c);
                }
            }
            many => {
                for &i in many {
                    let child = scene.spawn(
                        model.meshes.get(i).map_or("Mesh", |m| m.name.as_str()),
                        Some(e),
                    );
                    if let Some(r) = renderer(i) {
                        scene.insert(child, r);
                    }
                    if let Some(b) = shapes(i) {
                        scene.insert(child, b);
                    }
                    if let Some(s) = skin(i, node, depth + 1) {
                        scene.insert(child, s);
                    }
                    if extras && let Some(c) = collider(node) {
                        scene.insert(child, c);
                    }
                }
            }
        }
        if extras {
            if let Some(l) = &node.light {
                scene.insert(e, model_light(l));
            }
            if let Some(c) = &node.camera {
                scene.insert(e, model_camera(c));
            }
        }
        for &c in node.children.iter().rev() {
            stack.push((c, e, depth + 1));
        }
    }
    // A model with animations plays its first, looping, once placed.
    if extras && !model.animations.is_empty() {
        scene.insert(
            root,
            umbara_scene::components::Animation {
                clip: umbara_scene::components::AnimationClipRef::new(format!("{guid}#a0")),
                ..Default::default()
            },
        );
    }
}

/// A model file's light as a Light. Intensities over 683 lm/W, as Blender exports them: back to
/// a sun's W/m² and a point or spot light's W over 4π, which light a scene as they did there.
/// Without a range, where it's down to 1 %.
pub fn model_light(l: &umbara_assets::ModelLight) -> Light {
    use umbara_assets::ModelLightKind as K;
    let srgb = |c: f32| {
        if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.max(0.0).powf(1.0 / 2.4) - 0.055
        }
    };
    let kind = match l.kind {
        K::Directional => LightKind::Directional,
        K::Point => LightKind::Point,
        K::Spot => LightKind::Spot,
    };
    let intensity = (l.intensity / 683.0).max(0.0);
    let range = l
        .range
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or_else(|| (intensity / 0.01).sqrt().clamp(1.0, 200.0));
    Light {
        kind,
        color: umbara_scene::components::Color::rgb(
            srgb(l.color[0]),
            srgb(l.color[1]),
            srgb(l.color[2]),
        ),
        intensity,
        range,
        spot_angle: (l.outer_cone.to_degrees() * 2.0).clamp(1.0, 179.0),
        inner_spot_angle: (l.inner_cone.to_degrees() * 2.0).clamp(0.0, 179.0),
        light_size: if kind == LightKind::Directional {
            Light::default().light_size
        } else {
            0.5
        },
        ..Default::default()
    }
}

/// A model file's camera as a Camera.
pub fn model_camera(c: &umbara_assets::ModelCamera) -> Camera {
    use umbara_scene::components::Projection;
    Camera {
        projection: if c.orthographic {
            Projection::Orthographic
        } else {
            Projection::Perspective
        },
        field_of_view: c.yfov.to_degrees().clamp(1.0, 179.0),
        orthographic_size: c.half_height.max(0.01),
        near: c.near.max(0.001),
        far: c.far.filter(|f| f.is_finite()).unwrap_or(1000.0),
        ..Default::default()
    }
}

/// The centre and radius of what the scene's meshes cover: once they're imported; never
/// when there are none (or none that will come: a model's that failed to import).
pub(crate) fn bounds(scene: &Scene, assets: &mut Assets) -> Made<(Vec3, f32)> {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    let mut any = false;
    for e in scene.walk() {
        let Some(mr) = scene.get::<MeshRenderer>(e) else {
            continue;
        };
        let Some(mesh) = assets.cache.mesh(assets.db, &mr.mesh.0) else {
            if mesh_will_come(&mr.mesh.0, assets) {
                return Made::Waiting;
            }
            continue;
        };
        let m = scene.global_matrix(e);
        for x in [mesh.min.x, mesh.max.x] {
            for y in [mesh.min.y, mesh.max.y] {
                for z in [mesh.min.z, mesh.max.z] {
                    let p = m.transform_point3(Vec3::new(x, y, z));
                    lo = lo.min(p);
                    hi = hi.max(p);
                }
            }
        }
        any = true;
    }
    if any {
        Made::Done(((lo + hi) * 0.5, ((hi - lo).length() * 0.5).max(0.01)))
    } else {
        Made::Never("Nothing to show")
    }
}

/// Whether the mesh `r`, not there yet, can still come: not a built-in one (they're there
/// or never), not one of a model already read (or that failed to be).
fn mesh_will_come(r: &str, assets: &Assets) -> bool {
    let r = r.split('@').next().unwrap_or(r);
    if r.is_empty() || r.starts_with("builtin:") {
        return false;
    }
    match r.split_once('#') {
        Some((guid, _)) => !assets.cache.has_model(guid),
        None => true,
    }
}

/// `src` as the preview shows it: as it is (0), or one channel (1 to 4: red, green, blue,
/// alpha) in grey, opaque.
fn channel_image(src: &egui::ColorImage, channel: u8) -> egui::ColorImage {
    if channel == 0 {
        return src.clone();
    }
    let mut out = src.clone();
    for p in &mut out.pixels {
        let [r, g, b, a] = p.to_srgba_unmultiplied();
        let v = match channel {
            1 => r,
            2 => g,
            3 => b,
            _ => a,
        };
        *p = Color32::from_gray(v);
    }
    out
}

fn color_image(img: &ImageData) -> egui::ColorImage {
    let img = umbara_assets::import::fit_size(img.clone(), 1024);
    egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba)
}

/// A font: sample text at a few sizes, drawn with it.
fn font_ui(ui: &mut Ui, guid: &str, assets: &mut Assets) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    // The same fonts the Game view's interface has.
    let id = egui::Id::new("game-ui-textures");
    let mut textures: umbara_runtime::ui::UiTextures =
        ctx.data_mut(|d| d.get_temp(id)).unwrap_or_default();
    let family = textures.font(&ctx, assets.db, assets.cache, guid);
    ctx.data_mut(|d| d.insert_temp(id, textures));
    let area = ui.max_rect();
    let p = ui.painter();
    let mut y = area.top() + 6.0;
    for (text, size) in [
        ("Aa Bb Cc", 34.0),
        ("The quick brown fox jumps over the lazy dog", 18.0),
        ("ÁÉÍÓÚ Ñ ¿? ¡! 0123456789", 14.0),
    ] {
        let galley = p.layout(
            text.to_owned(),
            egui::FontId::new(size, family.clone()),
            t.text,
            area.width() - 12.0,
        );
        let h = galley.size().y;
        p.galley(pos2(area.left() + 6.0, y), galley, t.text);
        y += h + 6.0;
    }
}

/// A checkerboard behind transparent images.
fn checker(ui: &Ui, rect: Rect) {
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, 0.0, Color32::from_gray(200));
    let s = 8.0;
    let (cols, rows) = (
        (rect.width() / s).ceil() as i32,
        (rect.height() / s).ceil() as i32,
    );
    for y in 0..rows {
        for x in (y % 2..cols).step_by(2) {
            p.rect_filled(
                Rect::from_min_size(rect.min + vec2(x as f32 * s, y as f32 * s), vec2(s, s)),
                0.0,
                Color32::from_gray(150),
            );
        }
    }
}

fn waiting(ui: &Ui, area: Rect) {
    message(ui, area, "Importing…");
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
}

fn message(ui: &Ui, area: Rect, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.painter().text(
        area.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(12.0),
        t.text_faint,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_assets::{ModelMesh, ModelNode};

    /// A model's nodes become entities in its order; a node with two meshes gets a child for
    /// each, every mesh with the model's own material.
    /// A rigged model placed: its mesh gets a Skin naming its bones, its top an Animation
    /// with the model's clip; the clip turns the bone and the mesh follows it.
    #[test]
    fn rigged_models_are_placed_skinned_and_animated() {
        use umbara_scene::components::{Animation, Skin};
        let dir = std::env::temp_dir().join(format!("umbara-rig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            dir.join("strip.gltf"),
            umbara_assets::testing::skinned_gltf(),
        );
        let (db, _) = umbara_assets::AssetDb::open(&dir);
        let mut cache = umbara_assets::AssetCache::default();
        let guid = db
            .guid(&dir.join("strip.gltf"))
            .unwrap_or_default()
            .to_owned();
        let Ok(model) = cache.model(&db, &guid) else {
            unreachable!("imported");
        };
        let mut scene = Scene::new("t");
        let root = scene.spawn("Strip Model", None);
        spawn_model(&mut scene, &guid, &model, root, true);
        let Some(strip) = scene.find("Strip") else {
            unreachable!("the mesh's node");
        };
        let skin = scene.get::<Skin>(strip);
        assert!(skin.as_ref().is_some_and(|s| s.root_up == 1
            && s.bones == ["Root", "Root/Tip"]
            && s.skin.0 == format!("{guid}#s0")));
        let anim = scene.get::<Animation>(root);
        assert!(anim.is_some_and(|a| a.clip.0 == format!("{guid}#a0")));
        let Some(clip) =
            umbara_runtime::frame::animation_clip(&db, &mut cache, &format!("{guid}#a0"))
        else {
            unreachable!("the model's clip");
        };
        let mut state = umbara_runtime::frame::FrameState::default();
        let mut posed_at = |scene: &Scene, state: &mut umbara_runtime::frame::FrameState| {
            let items = umbara_runtime::frame::free_view_items(
                scene,
                &scene.world_pass(),
                &db,
                &mut cache,
                state,
                &|_| false,
                Vec3::new(0.0, 1.0, 5.0),
                1.0,
                None,
            );
            let item = items.into_iter().find(|i| i.skin.is_some());
            let Some((item, skin)) = item.and_then(|i| Some((i.clone(), i.skin?))) else {
                unreachable!("the strip is skinned");
            };
            // Posed as the GPU poses it.
            let mut posed = umbara_assets::MeshData::default();
            item.mesh.skin_into(&skin.bones, &mut posed);
            (Vec3::from(posed.positions[3]), skin)
        };
        let (rest, _) = posed_at(&scene, &mut state);
        assert!(
            rest.distance(Vec3::new(0.1, 2.0, 0.0)) < 1e-4,
            "at rest: {rest}"
        );
        umbara_scene::animation::apply(&mut scene, root, &clip, 1.0);
        let (bent, first) = posed_at(&scene, &mut state);
        assert!(
            bent.distance(Vec3::new(-1.0, 1.1, 0.0)) < 1e-3,
            "bent: {bent}"
        );
        // The next frame remembers where the bones were, for their motion.
        umbara_scene::animation::apply(&mut scene, root, &clip, 0.5);
        let (half, second) = posed_at(&scene, &mut state);
        assert_eq!(second.prev, first.bones, "last frame's bones");
        assert_ne!(second.bones, first.bones);
        assert!(half.x > -1.0 && half.x < 0.1, "half way: {half}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_lights_and_cameras_become_components() {
        let spot = umbara_assets::ModelLight {
            kind: umbara_assets::ModelLightKind::Spot,
            color: [1.0, 0.0, 0.0],
            // Blender's 4π W (1 W/sr), as it exports it.
            intensity: 683.0,
            range: None,
            inner_cone: 0.2,
            outer_cone: 0.4,
        };
        let l = model_light(&spot);
        assert_eq!(l.kind, LightKind::Spot);
        assert!((l.intensity - 1.0).abs() < 1e-4, "{}", l.intensity);
        assert!((l.spot_angle - 0.8f32.to_degrees()).abs() < 1e-3);
        assert!(l.range > 1.0 && l.range.is_finite());
        assert!(
            (l.color.r - 1.0).abs() < 1e-4 && l.color.g == 0.0,
            "{:?}",
            l.color
        );
        let sun = model_light(&umbara_assets::ModelLight {
            kind: umbara_assets::ModelLightKind::Directional,
            // A sun of 3 W/m².
            intensity: 3.0 * 683.0,
            ..spot
        });
        assert!((sun.intensity - 3.0).abs() < 1e-4, "{}", sun.intensity);
        let c = model_camera(&umbara_assets::ModelCamera {
            orthographic: false,
            yfov: 1.0,
            half_height: 5.0,
            near: 0.1,
            far: None,
        });
        assert!((c.field_of_view - 1f32.to_degrees()).abs() < 1e-3);
        assert_eq!(c.far, 1000.0);
    }

    #[test]
    fn models_spawn_their_nodes_and_meshes() {
        let mesh = |name: &str| ModelMesh {
            name: name.to_owned(),
            data: umbara_assets::mesh::builtin("cube").unwrap_or_default(),
            color: [1.0; 4],
            texture: None,
            material: Default::default(),
        };
        let node = |name: &str, meshes: Vec<usize>, children: Vec<usize>| ModelNode {
            name: name.to_owned(),
            position: Vec3::X,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            meshes,
            children,
            light: None,
            camera: None,
            skin: None,
            hidden: false,
            collider: None,
        };
        let model = ModelData {
            meshes: vec![mesh("Body"), mesh("Wheel"), mesh("Glass")],
            nodes: vec![
                node("Car", vec![0], vec![1]),
                node("Front", vec![1, 2], vec![]),
            ],
            roots: vec![0],
            ..Default::default()
        };
        let mut scene = Scene::new("t");
        let root = scene.spawn("Model", None);
        spawn_model(&mut scene, "g", &model, root, true);
        let names: Vec<String> = scene.walk().into_iter().map(|e| scene.name(e)).collect();
        assert_eq!(names, ["Model", "Car", "Front", "Wheel", "Glass"]);
        let Some(car) = scene.find("Car") else {
            unreachable!("spawned");
        };
        assert_eq!(scene.transform(car).position, Vec3::X);
        let Some(glass) = scene
            .find("Glass")
            .and_then(|e| scene.get::<MeshRenderer>(e))
        else {
            unreachable!("a renderer per mesh");
        };
        assert_eq!(glass.mesh.0, "g#m2");
        assert_eq!(glass.material.0, "g#mat2");
        assert!(previewable(AssetKind::Audio) && !previewable(AssetKind::Scene));
    }

    /// A model the engine saved places its parts' colliders; a hidden part with a collider is
    /// that collider alone (on, not drawn), one without is switched off.
    #[test]
    fn saved_models_place_their_colliders() {
        use umbara_assets::model_file::{self, ColliderKind, ModelPart, NodeCollider};
        use umbara_scene::components::{Collider, ColliderShape};
        let dir = std::env::temp_dir().join(format!("umbara-saved-model-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut road = ModelPart::new("Road", umbara_assets::modeling::cuboid(Vec3::ONE, 0.0, 0));
        road.collider = Some(NodeCollider {
            collider: ColliderKind::Mesh,
            physics_material: Some("ice".into()),
            trigger: false,
        });
        let mut gate = ModelPart::new("Gate", umbara_assets::modeling::cuboid(Vec3::ONE, 0.0, 0));
        gate.collider = Some(NodeCollider {
            collider: ColliderKind::Box,
            physics_material: None,
            trigger: true,
        });
        gate.hidden = true;
        let mut lid = ModelPart::new("Lid", umbara_assets::modeling::cuboid(Vec3::ONE, 0.0, 0));
        lid.hidden = true;
        let path = dir.join("Piece.glb");
        let saved = model_file::save(
            &path,
            &model_file::glb("Piece", &[road, gate, lid]),
            &Default::default(),
        );
        assert!(saved.is_ok(), "{saved:?}");
        let model = umbara_assets::import::load_model(&path).unwrap_or_default();
        let mut scene = Scene::new("t");
        let root = scene.spawn("Model", None);
        spawn_model(&mut scene, "g", &model, root, true);
        let road = scene.find("Road").and_then(|e| scene.get::<Collider>(e));
        assert!(road.is_some_and(|c| c.shape == ColliderShape::Mesh
            && c.material.0 == "ice"
            && !c.is_trigger));
        let gate = scene.find("Gate");
        assert!(gate.is_some_and(|e| scene.is_active(e)));
        let drawn = gate.and_then(|e| scene.get::<MeshRenderer>(e));
        assert!(drawn.is_some_and(|r| !r.enabled));
        let gate = gate.and_then(|e| scene.get::<Collider>(e));
        assert!(gate.is_some_and(|c| c.shape == ColliderShape::Box && c.is_trigger));
        let lid = scene.find("Lid");
        assert!(lid.is_some_and(|e| !scene.is_active(e)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A prefab's thumbnail scene: the prefab, a sun, and a camera looking at it from far
    /// enough to see it whole.
    #[test]
    fn prefab_thumbnails_frame_the_prefab() {
        let dir = std::env::temp_dir().join(format!("umbara-thumb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let mut prefab = Scene::new("Box");
        let e = prefab.spawn("Box", None);
        prefab.insert(e, MeshRenderer::default());
        let path = dir.join("Box.uprefab");
        let _ = std::fs::write(&path, prefab.to_ron().unwrap_or_default());
        let (db, _) = umbara_assets::AssetDb::open(&dir);
        let mut cache = umbara_assets::AssetCache::default();
        let graphics = Default::default();
        let mut assets = Assets {
            db: &db,
            cache: &mut cache,
            graphics: &graphics,
        };
        let Some(scene) = asset_scene(&path, &mut assets).done() else {
            unreachable!("the prefab is read");
        };
        assert!(scene.find("Box").is_some() && scene.find("Sun").is_some());
        let Some(cam) = scene.find("Camera") else {
            unreachable!("a camera");
        };
        let t = scene.transform(cam);
        // It looks at the box (at the origin), from outside it.
        let to = (Vec3::ZERO - t.position).normalize();
        assert!((t.rotation * Vec3::NEG_Z).dot(to) > 0.99);
        assert!(t.position.length() > 1.5);
        assert!(crate::project_browser::has_thumbnail(AssetKind::Material));
        assert!(!crate::project_browser::has_thumbnail(AssetKind::Script));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A prefab with no mesh (or only one that will never come) has no picture to wait for:
    /// its thumbnail is never made, and its preview says so without asking for frames.
    #[test]
    fn prefabs_with_nothing_to_show_are_not_waited_for() {
        let dir = std::env::temp_dir().join(format!("umbara-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let mut prefab = Scene::new("Empty");
        let e = prefab.spawn("Empty", None);
        // A mesh of a built-in shape there isn't.
        prefab.insert(
            e,
            MeshRenderer {
                mesh: MeshRef::new("builtin:nothing"),
                ..Default::default()
            },
        );
        let path = dir.join("Empty.uprefab");
        let _ = std::fs::write(&path, prefab.to_ron().unwrap_or_default());
        let (db, _) = umbara_assets::AssetDb::open(&dir);
        let mut cache = umbara_assets::AssetCache::default();
        let graphics = Default::default();
        let mut assets = Assets {
            db: &db,
            cache: &mut cache,
            graphics: &graphics,
        };
        assert!(matches!(
            asset_scene(&path, &mut assets),
            Made::Never("Nothing to show")
        ));
        let guid = db.guid(&path).unwrap_or_default().to_owned();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let Ok(p) = umbara_scene::prefab::Prefab::from_ron(&guid, &text) else {
            unreachable!("read");
        };
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, crate::theme::UiFont::default());
        let mut preview = Preview::default();
        // The first frames of a new context ask for more on their own: the last one counts.
        let mut delay = None;
        for _ in 0..4 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                preview.ui(ui, &path, &guid, &mut assets, None, Some(&p));
            });
            out.textures_delta.clear();
            delay = out
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|v| v.repaint_delay);
        }
        assert!(
            delay.is_some_and(|d| d > std::time::Duration::from_secs(1)),
            "{delay:?} {:?}",
            ctx.repaint_causes()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Material thumbnails: a sphere with the material, a sun and a camera that sees it.
    #[test]
    fn material_scenes_show_a_sphere_with_the_material() {
        let scene = material_scene("m");
        let Some(sphere) = scene
            .find("Sphere")
            .and_then(|e| scene.get::<MeshRenderer>(e))
        else {
            unreachable!("a sphere");
        };
        assert_eq!(sphere.material.0, "m");
        assert!(
            scene
                .find("Sun")
                .and_then(|e| scene.get::<Light>(e))
                .is_some()
        );
        let Some(cam) = scene.find("Camera") else {
            unreachable!("a camera");
        };
        // Looking down -Z at the sphere, which fills most of its view.
        let p = scene.transform(cam).position;
        assert!(p.z > 1.0 && p.x == 0.0 && p.y == 0.0);
        let disc = thumbnail_disc();
        assert!(disc > 0.85 && disc < 1.0, "{disc}");
        // Straight on and far, the outline shrinks with the distance.
        assert!(
            (disc_fraction(0.5, 100.0, 30.0) - 0.005 / (15f32.to_radians()).tan()).abs() < 1e-4
        );
    }
}
