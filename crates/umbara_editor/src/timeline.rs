//! The Animation window: the selected entity's animation clip on a timeline. Its tracks down
//! the left, their keys as diamonds along time, a playhead to scrub with. **Preview** shows
//! the clip at the playhead in the Scene view (the scene goes back as it was afterwards);
//! with **Record** on, moving, turning or scaling the animated entity or its children (or
//! changing a property a track animates) keys it at the playhead.

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use umbara_scene::animation::{self, AnimationClip, AnimationTrack, KeyValue};
use umbara_scene::components::{Animation, AnimationClipRef, EntityId};
use umbara_scene::{Entity, Scene, SceneData};

use crate::inspector::Context;
use crate::theme::Tokens;
use crate::widgets;

/// The scene before Preview, put back after it.
pub struct Preview {
    pub before: SceneData,
    pub root: EntityId,
}

/// What the window asks of the editor.
pub enum TimelineAction {
    /// Preview starts: the editor stops recording edits for undo.
    StartPreview,
    /// Preview ends: the scene as it was.
    EndPreview(Box<SceneData>),
    Error(String),
    /// An asset was made (a clip): the project's assets are to be read again.
    Created,
}

pub struct Timeline {
    /// The playhead, in seconds.
    pub time: f32,
    /// The tracks scrolled past (whole rows), when there are more than fit.
    scroll: usize,
    /// Pixels per second.
    zoom: f32,
    pub preview: Option<Preview>,
    playing: bool,
    pub recording: bool,
    /// The selected key: its track and index.
    selected: Option<(usize, usize)>,
    /// A key being dragged: its track and index.
    drag: Option<(usize, usize)>,
    /// The playhead was moved: the clip is applied again (in preview).
    dirty: bool,
    /// Recording: the transforms of the animated entities as last seen, to see them move.
    seen: Vec<(String, String, KeyValue)>,
}

impl Default for Timeline {
    fn default() -> Self {
        Timeline {
            time: 0.0,
            scroll: 0,
            zoom: 160.0,
            preview: None,
            playing: false,
            recording: false,
            selected: None,
            drag: None,
            dirty: true,
            seen: Vec::new(),
        }
    }
}

const ROW: f32 = 22.0;
const LIST_W: f32 = 230.0;
const RULER: f32 = 22.0;
/// Keys snap to frames of 1/30 s.
const FRAME: f32 = 1.0 / 30.0;

fn snap(t: f32) -> f32 {
    ((t / FRAME).round() * FRAME).max(0.0)
}

/// The entity whose Animation the window shows: the selected one, or the nearest above it
/// with an Animation component.
fn animated(scene: &Scene, selected: Option<Entity>) -> Option<Entity> {
    let e = selected?;
    scene
        .ancestors_and_self(e)
        .find(|&a| scene.has::<Animation>(a))
}

/// Writes `clip` back to its file (and forgets the cached copy).
fn save(ctx: &mut Context, guid: &str, clip: &AnimationClip) -> Option<String> {
    let path = ctx.db.path(guid)?.to_owned();
    ctx.cache.invalidate(&[guid.to_owned()]);
    ctx.write_asset(&path, &clip.to_ron())
        .err()
        .map(|e| format!("{}: {e}", path.display()))
}

impl Timeline {
    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Ends preview (Play mode, another scene): the scene as it was before it.
    pub fn end_preview(&mut self) -> Option<SceneData> {
        self.playing = false;
        self.recording = false;
        self.preview.take().map(|p| p.before)
    }

    /// The window. `selected` is the Hierarchy's selection; `dt` this frame's seconds.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        scene: &mut Scene,
        selected: Option<Entity>,
        ctx: &mut Context,
        dt: f32,
    ) -> Option<TimelineAction> {
        let t = Tokens::get(ui.ctx());
        // While previewing, the window stays on the entity it previews.
        let root = match &self.preview {
            Some(p) => scene.entity(p.root),
            None => animated(scene, selected),
        };
        let Some(root) = root else {
            // Something selected without an Animation: one made for it, with its clip.
            let Some(e) = selected else {
                crate::animator_graph::empty_page(
                    ui,
                    "Select an entity to animate it.",
                    "Its Animation component's clip shows here, on a timeline.",
                    None,
                );
                return None;
            };
            let name = scene.name(e);
            let create = crate::animator_graph::empty_page(
                ui,
                &format!("{name} has no Animation."),
                "Create one: a clip in Assets/Animations, played by an Animation component \
                 added to it.",
                Some("Create Animation"),
            );
            if !create {
                return None;
            }
            let path = crate::animator_graph::new_animation_path(ctx.db.root(), &name, "uanim");
            return Some(
                match umbara_assets::write_new_asset(&path, AnimationClip::default().to_ron()) {
                    Ok(g) => {
                        scene.insert(
                            e,
                            Animation {
                                clip: AnimationClipRef::new(g),
                                ..Default::default()
                            },
                        );
                        TimelineAction::Created
                    }
                    Err(e) => TimelineAction::Error(e),
                },
            );
        };
        let anim = scene.get::<Animation>(root)?;
        let guid = anim.clip.0.clone();
        let mut action = None;
        // No clip yet: one made next to the scene's assets, named after the entity.
        if guid.is_empty() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(format!("{} has no animation clip.", scene.name(root)))
                        .color(t.text_faint),
                );
                if ui.button("Create Animation Clip").clicked() {
                    let name = scene.name(root);
                    let path =
                        crate::animator_graph::new_animation_path(ctx.db.root(), &name, "uanim");
                    match umbara_assets::write_new_asset(&path, AnimationClip::default().to_ron()) {
                        Ok(g) => {
                            let mut a = anim.clone();
                            a.clip = AnimationClipRef::new(g);
                            scene.insert(root, a);
                            action = Some(TimelineAction::Created);
                        }
                        Err(e) => action = Some(TimelineAction::Error(e)),
                    }
                }
            });
            return action;
        }
        let Some(text) = ctx.cache.text(ctx.db, &guid) else {
            ui.label(RichText::new("The clip can't be found.").color(t.danger));
            return None;
        };
        let mut clip = match AnimationClip::from_ron(&text) {
            Ok(c) => c,
            Err(e) => {
                ui.label(RichText::new(format!("The clip can't be read: {e}")).color(t.danger));
                return None;
            }
        };
        let before = clip.clone();
        let length = clip.length().max(1.0);

        // ---- Toolbar ----
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            let previewing = self.preview.is_some();
            if ui
                .selectable_label(previewing, "Preview")
                .on_hover_text("Shows the clip at the playhead in the Scene view")
                .clicked()
            {
                if previewing {
                    if let Some(before) = self.end_preview() {
                        action = Some(TimelineAction::EndPreview(Box::new(before)));
                    }
                } else {
                    self.preview = Some(Preview {
                        before: scene.to_data(),
                        root: scene.id(root),
                    });
                    self.dirty = true;
                    action = Some(TimelineAction::StartPreview);
                }
            }
            let rec =
                RichText::new("● Record").color(if self.recording { t.danger } else { t.text_dim });
            if ui
                .selectable_label(self.recording, rec)
                .on_hover_text("Changes to the animated entities become keys at the playhead")
                .clicked()
            {
                self.recording = !self.recording;
                if self.recording && self.preview.is_none() {
                    self.preview = Some(Preview {
                        before: scene.to_data(),
                        root: scene.id(root),
                    });
                    self.dirty = true;
                    action = Some(TimelineAction::StartPreview);
                }
            }
            let play = if self.playing { "Pause" } else { "Play" };
            if ui.button(play).clicked() && self.preview.is_some() {
                self.playing = !self.playing;
            }
            ui.separator();
            let mut time = self.time;
            if crate::number::number(
                ui,
                &mut time,
                crate::number::NumberOpts {
                    speed: 0.01,
                    range: Some((0.0, 3600.0)),
                    decimals: 2,
                    suffix: " s",
                    width: Some(70.0),
                    mixed: false,
                },
            )
            .changed()
            {
                self.time = time;
                self.dirty = true;
            }
            ui.separator();
            let resp = ui.button("Add Property");
            egui::Popup::menu(&resp).show(|ui| {
                ui.set_min_width(260.0);
                for (path, property) in properties(scene, root) {
                    let label = if path.is_empty() {
                        property.clone()
                    } else {
                        format!("{path} › {property}")
                    };
                    let has = clip
                        .tracks
                        .iter()
                        .any(|tr| tr.path == path && tr.property == property);
                    if ui.add_enabled(!has, egui::Button::new(label)).clicked() {
                        let mut track = AnimationTrack {
                            path,
                            property,
                            keys: Vec::new(),
                        };
                        if let Some(v) = animation::read(scene, root, &track) {
                            track.set_key(snap(self.time), v);
                        }
                        clip.tracks.push(track);
                    }
                }
            });
            if ui
                .button("Key")
                .on_hover_text("Keys every track's current value at the playhead")
                .clicked()
            {
                let at = snap(self.time);
                for track in &mut clip.tracks {
                    if let Some(v) = animation::read(scene, root, track) {
                        track.set_key(at, v);
                    }
                }
            }
            if ui
                .button("Event")
                .on_hover_text(
                    "An event at the playhead: scripts on the entity hear it \
                     (on_animation_event); name it in the clip's Inspector",
                )
                .clicked()
            {
                let at = snap(self.time);
                clip.events.push(umbara_scene::animation::AnimationEvent {
                    time: at,
                    name: format!("event{}", clip.events.len() + 1),
                    value: String::new(),
                });
                clip.events.sort_by(|a, b| a.time.total_cmp(&b.time));
            }
            ui.label(
                RichText::new(format!(
                    "{} · {} s",
                    ctx.db
                        .path(&guid)
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    clip.length()
                ))
                .size(11.5)
                .color(t.text_faint),
            );
        });
        ui.add_space(2.0);

        // ---- Recording: what changed becomes keys ----
        if self.recording && self.preview.is_some() && !self.dirty {
            let at = snap(self.time);
            // The animated entities' transforms, keyed when moved (tracks made as needed).
            for e in scene.subtree(root) {
                let Some(path) = animation::path_of(scene, root, e) else {
                    continue;
                };
                for field in ["position", "rotation", "scale"] {
                    let property = format!("Transform.{field}");
                    let i = clip
                        .tracks
                        .iter()
                        .position(|tr| tr.path == path && tr.property == property);
                    let sampled = i.and_then(|i| clip.tracks[i].sample(self.time));
                    let probe = AnimationTrack {
                        path: path.clone(),
                        property: property.clone(),
                        keys: Vec::new(),
                    };
                    let Some(now) = animation::read(scene, root, &probe) else {
                        continue;
                    };
                    let last = self.last_seen(&path, &property);
                    // Rotations keep turning the short way from what was there.
                    let now = if property == "Transform.rotation" {
                        animation::continuous(sampled.as_ref().or(last.as_ref()), now)
                    } else {
                        now
                    };
                    let moved = match (&sampled, &last) {
                        (Some(s), _) => !animation::same(s, &now),
                        (None, Some(l)) => !animation::same(l, &now),
                        (None, None) => false,
                    };
                    if moved {
                        match i {
                            Some(i) => {
                                clip.tracks[i].set_key(at, now.clone());
                            }
                            None => {
                                // A new track: from what it was, to where it is now.
                                let mut track = probe;
                                if let Some(l) = last.clone().filter(|_| at > 0.0) {
                                    track.set_key(0.0, l);
                                }
                                track.set_key(at, now.clone());
                                clip.tracks.push(track);
                            }
                        }
                    }
                    self.remember(&path, &property, now);
                }
            }
            // Other tracks: a property changed in the Inspector.
            for track in &mut clip.tracks {
                if track.property.starts_with("Transform.") {
                    continue;
                }
                if let (Some(now), Some(s)) =
                    (animation::read(scene, root, track), track.sample(self.time))
                    && !animation::same(&now, &s)
                {
                    track.set_key(at, now);
                }
            }
        }

        // ---- Tracks and keys ----
        let avail = ui.available_rect_before_wrap();
        // As tall as the panel has room for, never taller (the panel would grow past the
        // window): tracks that don't fit scroll with the wheel.
        let height = (avail.height() - 60.0).max(RULER + ROW + 6.0);
        let (area, _) = ui.allocate_exact_size(vec2(avail.width(), height), Sense::hover());
        let fit = (((height - RULER - 6.0) / ROW).floor() as usize).max(1);
        let last = clip.tracks.len().saturating_sub(fit);
        if ui.rect_contains_pointer(area) && !ui.input(|i| i.modifiers.command) {
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel < -0.5 {
                self.scroll += 1;
            } else if wheel > 0.5 {
                self.scroll = self.scroll.saturating_sub(1);
            }
        }
        self.scroll = self.scroll.min(last);
        let first = self.scroll;
        let list = Rect::from_min_size(area.min, vec2(LIST_W, area.height()));
        let lane = Rect::from_min_max(pos2(list.right() + 1.0, area.top()), area.max);
        let p = ui.painter_at(area);
        p.rect_filled(list, 0.0, t.panel);
        p.rect_filled(lane, 0.0, t.field);
        // The ruler: a tick a tenth of a second, a number every second.
        let zoom = self.zoom;
        let x_of = |time: f32| lane.left() + 8.0 + time * zoom;
        let time_of = |x: f32| (x - lane.left() - 8.0) / zoom;
        let ruler = Rect::from_min_size(lane.min, vec2(lane.width(), RULER));
        p.rect_filled(ruler, 0.0, t.panel);
        let end = time_of(lane.right()).ceil() as i32 * 10;
        for i in 0..=end.max(0) {
            let x = x_of(i as f32 / 10.0);
            let major = i % 10 == 0;
            let h = if major { 9.0 } else { 4.0 };
            p.line_segment(
                [pos2(x, ruler.bottom() - h), pos2(x, ruler.bottom())],
                Stroke::new(1.0, t.text_faint),
            );
            if major {
                p.text(
                    pos2(x + 3.0, ruler.top() + 2.0),
                    egui::Align2::LEFT_TOP,
                    format!("{}", i / 10),
                    egui::FontId::proportional(10.5),
                    t.text_dim,
                );
                p.line_segment(
                    [pos2(x, ruler.bottom()), pos2(x, lane.bottom())],
                    Stroke::new(1.0, t.separator),
                );
            }
        }
        // Its events: marks along the ruler, named when hovered.
        for (i, ev) in clip.events.iter().enumerate() {
            let x = x_of(ev.time);
            if x < lane.left() || x > lane.right() {
                continue;
            }
            let tip = pos2(x, ruler.bottom());
            p.add(egui::Shape::convex_polygon(
                vec![
                    pos2(x - 4.0, ruler.bottom() - 7.0),
                    pos2(x + 4.0, ruler.bottom() - 7.0),
                    tip,
                ],
                t.accent,
                Stroke::NONE,
            ));
            let hit = Rect::from_center_size(pos2(x, ruler.bottom() - 4.0), vec2(10.0, 9.0));
            let label = if ev.value.is_empty() {
                ev.name.clone()
            } else {
                format!("{} ({})", ev.name, ev.value)
            };
            ui.interact(hit, ui.id().with(("event", i)), Sense::hover())
                .on_hover_text(format!("{label} at {:.2} s", ev.time));
        }
        // The clip's end.
        let xe = x_of(clip.length());
        p.line_segment(
            [pos2(xe, ruler.bottom()), pos2(xe, lane.bottom())],
            Stroke::new(1.0, t.text_faint.gamma_multiply(0.6)),
        );
        // Scrubbing: the ruler moves the playhead.
        let scrub = ui.interact(ruler, ui.id().with("ruler"), Sense::click_and_drag());
        if (scrub.clicked() || scrub.dragged())
            && let Some(pos) = scrub.interact_pointer_pos()
        {
            self.time = snap(time_of(pos.x));
            self.dirty = true;
        }
        // Zoom with Ctrl + wheel over the lanes.
        if ui.rect_contains_pointer(lane) {
            // Ctrl + wheel (or a pinch) zooms.
            let z = ui.input(|i| i.zoom_delta());
            if (z - 1.0).abs() > 1e-4 {
                self.zoom = (self.zoom * z).clamp(20.0, 2000.0);
            }
        }
        let mut remove_track = None;
        // Delete over the tracks removes the selected key, unless a field is being typed in.
        let mut delete_key = ui.input(|i| i.key_pressed(egui::Key::Delete))
            && ui.rect_contains_pointer(area)
            && !ui.ctx().egui_wants_keyboard_input();
        for (ti, track) in clip.tracks.iter_mut().enumerate() {
            // Those scrolled past, or below the panel: not drawn.
            if ti < first || ti >= first + fit {
                continue;
            }
            let y = area.top() + RULER + (ti - first) as f32 * ROW;
            let row = Rect::from_min_size(pos2(list.left(), y), vec2(list.width(), ROW));
            if ti % 2 == 1 {
                p.rect_filled(
                    Rect::from_min_max(pos2(area.left(), y), pos2(area.right(), y + ROW)),
                    0.0,
                    t.hover.gamma_multiply(0.25),
                );
            }
            let name = if track.path.is_empty() {
                track.property.clone()
            } else {
                format!("{} › {}", track.path, track.property)
            };
            p.text(
                pos2(row.left() + 8.0, row.center().y),
                egui::Align2::LEFT_CENTER,
                name,
                egui::FontId::proportional(12.0),
                t.text,
            );
            let x_rect =
                Rect::from_center_size(pos2(row.right() - 12.0, row.center().y), vec2(16.0, 16.0));
            let x = ui.interact(x_rect, ui.id().with(("remove-track", ti)), Sense::click());
            p.text(
                x_rect.center(),
                egui::Align2::CENTER_CENTER,
                "×",
                egui::FontId::proportional(13.0),
                if x.hovered() { t.danger } else { t.text_faint },
            );
            if x.on_hover_text("Remove this track").clicked() {
                remove_track = Some(ti);
            }
            // Keys: diamonds, dragged along time.
            for (ki, key) in track.keys.iter_mut().enumerate() {
                let c = pos2(x_of(key.time), y + ROW * 0.5);
                if c.x < lane.left() || c.x > lane.right() {
                    continue;
                }
                let hit = Rect::from_center_size(c, vec2(12.0, 14.0));
                let resp = ui.interact(hit, ui.id().with(("key", ti, ki)), Sense::click_and_drag());
                let on = self.selected == Some((ti, ki));
                diamond(&p, c, 5.0, if on { t.accent } else { t.text_dim }, t.panel);
                if resp.clicked() || resp.drag_started() {
                    self.selected = Some((ti, ki));
                    self.time = key.time;
                    self.dirty = true;
                }
                if resp.drag_started() {
                    self.drag = Some((ti, ki));
                }
                if self.drag == Some((ti, ki))
                    && resp.dragged()
                    && let Some(pos) = resp.interact_pointer_pos()
                {
                    key.time = snap(time_of(pos.x));
                    self.time = key.time;
                    self.dirty = true;
                }
                if resp.secondary_clicked() {
                    self.selected = Some((ti, ki));
                    delete_key = true;
                }
            }
            if self.drag.is_some_and(|(d, _)| d == ti) && !ui.input(|i| i.pointer.primary_down()) {
                // In time order again: the selection stays on the key it was on.
                let moved = sort_keys(track);
                if let Some((st, sk)) = &mut self.selected
                    && *st == ti
                    && let Some(to) = moved.iter().position(|&from| from == *sk)
                {
                    *sk = to;
                }
                self.drag = None;
            }
        }
        if let Some(ti) = remove_track {
            clip.tracks.remove(ti);
            self.selected = None;
        }
        if delete_key
            && let Some((ti, ki)) = self.selected.take()
            && let Some(track) = clip.tracks.get_mut(ti)
            && ki < track.keys.len()
        {
            track.keys.remove(ki);
        }
        // The playhead.
        let xp = x_of(self.time);
        if xp >= lane.left() {
            p.line_segment(
                [pos2(xp, lane.top()), pos2(xp, lane.bottom())],
                Stroke::new(1.5, Color32::from_rgb(235, 80, 80)),
            );
        }
        if clip.tracks.is_empty() {
            p.text(
                lane.center(),
                egui::Align2::CENTER_CENTER,
                "Add Property, or Record and move the entity",
                egui::FontId::proportional(12.0),
                t.text_faint,
            );
        }

        // ---- The selected key ----
        if let Some((ti, ki)) = self.selected
            && let Some(track) = clip.tracks.get_mut(ti)
            && let Some(key) = track.keys.get_mut(ki)
        {
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new(format!("Key at {:.2} s", key.time)).strong());
                crate::animation_editor::value_ui(
                    ui,
                    &mut key.value,
                    track.property.ends_with("texture"),
                    ctx,
                );
                widgets::combo("key-curve")
                    .selected_text(format!("{:?}", key.interpolation))
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        use umbara_scene::animation::Interpolation as I;
                        for i in [I::Linear, I::Smooth, I::Step] {
                            ui.selectable_value(&mut key.interpolation, i, format!("{i:?}"));
                        }
                    });
                ui.label(
                    RichText::new("Right-click or Delete removes a key · Ctrl+wheel zooms")
                        .size(11.0)
                        .color(t.text_faint),
                );
            });
        }

        // ---- Playing and previewing ----
        if self.playing && self.preview.is_some() {
            self.time = (self.time + dt) % length;
            self.dirty = true;
            ui.ctx().request_repaint();
        }
        if clip != before {
            self.dirty = true;
            if let Some(e) = save(ctx, &guid, &clip) {
                action = Some(TimelineAction::Error(e));
            }
        }
        if self.dirty && self.preview.is_some() {
            animation::apply(scene, root, &clip, self.time);
            // Where things are now: what recording compares with.
            self.seen.clear();
            for e in scene.subtree(root) {
                let Some(path) = animation::path_of(scene, root, e) else {
                    continue;
                };
                for field in ["position", "rotation", "scale"] {
                    let probe = AnimationTrack {
                        path: path.clone(),
                        property: format!("Transform.{field}"),
                        keys: Vec::new(),
                    };
                    if let Some(v) = animation::read(scene, root, &probe) {
                        self.remember(&path, &probe.property, v);
                    }
                }
            }
        }
        self.dirty = false;
        action
    }
}

/// Puts `track`'s keys in time order (as [`AnimationTrack::sort`]): where each key was before,
/// by its place now.
fn sort_keys(track: &mut AnimationTrack) -> Vec<usize> {
    let mut order: Vec<usize> = (0..track.keys.len()).collect();
    order.sort_by(|&a, &b| track.keys[a].time.total_cmp(&track.keys[b].time));
    track.sort();
    order
}

/// A key's diamond.
fn diamond(p: &egui::Painter, c: Pos2, r: f32, fill: Color32, outline: Color32) {
    let pts = vec![
        pos2(c.x, c.y - r),
        pos2(c.x + r, c.y),
        pos2(c.x, c.y + r),
        pos2(c.x - r, c.y),
    ];
    p.add(egui::Shape::convex_polygon(
        pts,
        fill,
        Stroke::new(1.0, outline),
    ));
}

/// What tracks can animate on `root` and its descendants: each component's numbers, vectors,
/// colours, checkboxes and asset references, as (path, `Component.field`).
fn properties(scene: &Scene, root: Entity) -> Vec<(String, String)> {
    use bevy_reflect::ReflectRef;
    let mut out = Vec::new();
    for e in scene.subtree(root) {
        let Some(path) = animation::path_of(scene, root, e) else {
            continue;
        };
        for info in umbara_scene::registry::components() {
            if info.hidden || info.name == "Script" || !info.has(scene.world(), e) {
                continue;
            }
            info.edit(scene.world(), e, &mut |c| {
                if let ReflectRef::Struct(s) = c.reflect_ref() {
                    for i in 0..s.field_len() {
                        let Some(name) = s.name_at(i) else { continue };
                        out.push((path.clone(), format!("{}.{name}", info.name)));
                    }
                }
            });
        }
    }
    // Only what a key can hold.
    out.retain(|(path, property)| {
        let probe = AnimationTrack {
            path: path.clone(),
            property: property.clone(),
            keys: Vec::new(),
        };
        animation::read(scene, root, &probe).is_some()
    });
    out
}

impl Timeline {
    fn last_seen(&self, path: &str, property: &str) -> Option<KeyValue> {
        self.seen
            .iter()
            .find(|(p, q, _)| p == path && q == property)
            .map(|(_, _, v)| v.clone())
    }

    fn remember(&mut self, path: &str, property: &str, v: KeyValue) {
        match self
            .seen
            .iter_mut()
            .find(|(p, q, _)| p == path && q == property)
        {
            Some(s) => s.2 = v,
            None => self.seen.push((path.to_owned(), property.to_owned(), v)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use umbara_scene::components::Transform;

    /// Recording: moving the animated entity at a time keys it there, and the clip's file
    /// has the track; the preview's scene is put back when it ends.
    #[test]
    fn recording_keys_what_moves() {
        let dir = std::env::temp_dir().join(format!("umbara-timeline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let Ok(guid) = umbara_assets::write_new_asset(
            &dir.join("Bob.uanim"),
            AnimationClip::default().to_ron(),
        ) else {
            unreachable!("written");
        };
        let (db, _) = umbara_assets::AssetDb::open(&dir);
        let mut cache = umbara_assets::AssetCache::default();
        let mut scripts = crate::inspector::ScriptFields::default();
        let mut clipboard = None;
        let tags = umbara_scene::tags::TagsAndLayers::default();
        let mut scene = Scene::new("t");
        let bob = scene.spawn("Bob", None);
        scene.insert(
            bob,
            Animation {
                clip: AnimationClipRef::new(guid.clone()),
                ..Default::default()
            },
        );
        let mut tl = Timeline::default();
        let mut frame = |tl: &mut Timeline, scene: &mut Scene| {
            let ctx = egui::Context::default();
            let mut ictx = Context {
                db: &db,
                cache: &mut cache,
                scripts: &mut scripts,
                clipboard: &mut clipboard,
                tags: &tags,
                light_layers: Vec::new(),
                entities: Default::default(),
                gpu: None,
                pending: None,
                file_edits: Vec::new(),
                mixed: Vec::new(),
                prefix: String::new(),
                events: Default::default(),
                view_camera: None,
                euler_edits: Vec::new(),
            };
            let mut out = ctx.run_ui(Default::default(), |ui| {
                tl.ui(ui, scene, Some(bob), &mut ictx, 0.0);
            });
            out.textures_delta.clear();
        };
        tl.preview = Some(Preview {
            before: scene.to_data(),
            root: scene.id(bob),
        });
        tl.recording = true;
        frame(&mut tl, &mut scene);
        // At one second, moved up two meters.
        tl.time = 1.0;
        tl.dirty = true;
        frame(&mut tl, &mut scene);
        scene.set_transform(bob, Transform::from_position(Vec3::new(0.0, 2.0, 0.0)));
        frame(&mut tl, &mut scene);
        let text = std::fs::read_to_string(dir.join("Bob.uanim")).unwrap_or_default();
        let Ok(clip) = AnimationClip::from_ron(&text) else {
            unreachable!("{text}");
        };
        let track = clip
            .tracks
            .iter()
            .find(|t| t.property == "Transform.position");
        let Some(track) = track else {
            unreachable!("{text}");
        };
        assert_eq!(
            track.keys.len(),
            2,
            "from where it was, to where it went: {text}"
        );
        assert_eq!(
            track.sample(1.0),
            Some(KeyValue::Vector(Vec3::new(0.0, 2.0, 0.0)))
        );
        assert_eq!(track.sample(0.0), Some(KeyValue::Vector(Vec3::ZERO)));
        // The preview's end gives the scene as it was.
        let Some(before) = tl.end_preview() else {
            unreachable!()
        };
        let back = Scene::from_data("t", &before);
        let Some(b) = back.find("Bob") else {
            unreachable!()
        };
        assert_eq!(back.transform(b).position, Vec3::ZERO);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A project folder (`tag`) with a clip of one position track, its keys at `times`
    /// (each key's value its time on x), and an entity "Bob" playing it.
    fn clip_scene(tag: &str, times: &[f32]) -> (std::path::PathBuf, Scene, Entity) {
        let dir = std::env::temp_dir().join(format!("umbara-tl-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let mut track = AnimationTrack {
            path: String::new(),
            property: "Transform.position".to_owned(),
            keys: Vec::new(),
        };
        for &t in times {
            track.keys.push(umbara_scene::animation::Keyframe {
                time: t,
                value: KeyValue::Vector(Vec3::new(t, 0.0, 0.0)),
                interpolation: Default::default(),
            });
        }
        let clip = AnimationClip {
            tracks: vec![track],
            ..Default::default()
        };
        let Ok(guid) = umbara_assets::write_new_asset(&dir.join("Bob.uanim"), clip.to_ron()) else {
            unreachable!("written");
        };
        let mut scene = Scene::new("t");
        let bob = scene.spawn("Bob", None);
        scene.insert(
            bob,
            Animation {
                clip: AnimationClipRef::new(guid),
                ..Default::default()
            },
        );
        (dir, scene, bob)
    }

    /// One frame of the window (in `ctx`, which keeps the focus between frames) with
    /// `events`; a text field above it has the keyboard when `typing`.
    fn timeline_frame(
        ctx: &egui::Context,
        dir: &std::path::Path,
        tl: &mut Timeline,
        scene: &mut Scene,
        bob: Entity,
        events: Vec<egui::Event>,
        typing: bool,
    ) {
        let (db, _) = umbara_assets::AssetDb::open(dir);
        let mut cache = umbara_assets::AssetCache::default();
        let mut scripts = crate::inspector::ScriptFields::default();
        let mut clipboard = None;
        let tags = umbara_scene::tags::TagsAndLayers::default();
        let mut ictx = Context {
            db: &db,
            cache: &mut cache,
            scripts: &mut scripts,
            clipboard: &mut clipboard,
            tags: &tags,
            light_layers: Vec::new(),
            entities: Default::default(),
            gpu: None,
            pending: None,
            file_edits: Vec::new(),
            mixed: Vec::new(),
            prefix: String::new(),
            events: Default::default(),
            view_camera: None,
            euler_edits: Vec::new(),
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 600.0))),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let mut text = String::from("0.5");
            let field = ui.text_edit_singleline(&mut text);
            if typing {
                field.request_focus();
            }
            tl.ui(ui, scene, Some(bob), &mut ictx, 0.0);
        });
        out.textures_delta.clear();
    }

    fn keys_in_file(dir: &std::path::Path) -> Vec<f32> {
        let text = std::fs::read_to_string(dir.join("Bob.uanim")).unwrap_or_default();
        AnimationClip::from_ron(&text)
            .map(|c| c.tracks[0].keys.iter().map(|k| k.time).collect())
            .unwrap_or_default()
    }

    /// A key dragged past the next one: let go, the keys are put in time order again, and
    /// the selection is still on the key that was dragged.
    #[test]
    fn a_dragged_key_stays_selected_when_the_keys_are_sorted() {
        // The first key (at 1 s) dragged to 3 s, past the one at 2 s.
        let (dir, mut scene, bob) = clip_scene("sort", &[3.0, 2.0]);
        let ctx = egui::Context::default();
        let mut tl = Timeline {
            selected: Some((0, 0)),
            drag: Some((0, 0)),
            ..Default::default()
        };
        timeline_frame(&ctx, &dir, &mut tl, &mut scene, bob, Vec::new(), false);
        assert_eq!(keys_in_file(&dir), [2.0, 3.0], "sorted");
        assert_eq!(tl.drag, None);
        assert_eq!(tl.selected, Some((0, 1)), "still the key dragged (at 3 s)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Delete removes the selected key, but not while a field is being typed in.
    #[test]
    fn delete_while_typing_keeps_the_key() {
        let (dir, mut scene, bob) = clip_scene("delete", &[1.0, 2.0]);
        let ctx = egui::Context::default();
        let delete = || {
            vec![
                egui::Event::PointerMoved(pos2(600.0, 300.0)),
                egui::Event::Key {
                    key: egui::Key::Delete,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let mut tl = Timeline {
            selected: Some((0, 1)),
            ..Default::default()
        };
        timeline_frame(&ctx, &dir, &mut tl, &mut scene, bob, Vec::new(), true);
        timeline_frame(&ctx, &dir, &mut tl, &mut scene, bob, delete(), true);
        assert_eq!(keys_in_file(&dir), [1.0, 2.0], "typing: the key stays");
        // Not typing: it goes.
        timeline_frame(&ctx, &dir, &mut tl, &mut scene, bob, Vec::new(), false);
        if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        timeline_frame(&ctx, &dir, &mut tl, &mut scene, bob, delete(), false);
        assert_eq!(keys_in_file(&dir), [1.0], "deleted");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
