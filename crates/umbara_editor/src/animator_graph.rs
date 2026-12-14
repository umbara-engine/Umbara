//! The Animator tab (beside Scene and Game): an animator controller's state machines as a
//! graph, a layer at a time, with its parameters and the settings of what's selected at the
//! side.
//!
//! - States are boxes: drag one to move it, click it to select it, right-click it to make a
//!   transition from it, make it the default state or delete it.
//! - **Entry** points at the layer's default state. Transitions from **Any State** can happen
//!   from every state.
//! - Transitions are arrows (from a box to another): click one to select it. To make one,
//!   right-click a state (or Any State), **Make Transition**, then click the state it goes to.
//! - Right-click the canvas to create a state; drag the empty canvas (or with the middle
//!   button) to pan; scroll to zoom; F frames the whole graph; Delete removes what's
//!   selected.
//! - While the game plays, the state the selected entity's Animator is in shows how far
//!   through it is.
//!
//! Changes are saved when the mouse is released; the file read again when it changes on disk
//! (the Inspector edited it, or an undo).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2};
use umbara_scene::animator::{
    ANY_STATE, AnimatorController, AnimatorLayer, BlendTree, ParameterKind, State, Transition,
};
use umbara_script::LiveAnimator;

use crate::inspector;
use crate::theme::{self, Tokens};
use crate::widgets;

/// A state's box (graph units).
const NODE: Vec2 = vec2(170.0, 40.0);
/// Where Entry and Any State are until moved.
const ENTRY_AT: [f32; 2] = [-260.0, 0.0];
const ANY_AT: [f32; 2] = [-260.0, 90.0];

/// A layer's state machine, to edit: its states, default state and transitions, and where
/// its Entry and Any State boxes are.
pub struct MachineMut<'a> {
    pub states: &'a mut Vec<State>,
    pub default_state: &'a mut String,
    pub transitions: &'a mut Vec<Transition>,
    pub entry: &'a mut Option<[f32; 2]>,
    pub any: &'a mut Option<[f32; 2]>,
}

/// Layer `layer`'s machine (0 the base one).
pub fn machine_mut(c: &mut AnimatorController, layer: usize) -> Option<MachineMut<'_>> {
    if layer == 0 {
        return Some(MachineMut {
            states: &mut c.states,
            default_state: &mut c.default_state,
            transitions: &mut c.transitions,
            entry: &mut c.entry_position,
            any: &mut c.any_state_position,
        });
    }
    let l = c.layers.get_mut(layer - 1)?;
    Some(MachineMut {
        states: &mut l.states,
        default_state: &mut l.default_state,
        transitions: &mut l.transitions,
        entry: &mut l.entry_position,
        any: &mut l.any_state_position,
    })
}

/// `base`, or `base 1`, `base 2`… whichever no state but `except` is called.
fn unique_name(states: &[State], base: &str, except: Option<usize>) -> String {
    let taken = |n: &str| {
        n == ANY_STATE
            || states
                .iter()
                .enumerate()
                .any(|(i, s)| Some(i) != except && s.name == n)
    };
    if !taken(base) {
        return base.to_owned();
    }
    (1..)
        .map(|k| format!("{base} {k}"))
        .find(|n| !taken(n))
        .unwrap_or_default()
}

impl MachineMut<'_> {
    /// Gives each state that has no place one (in rows of three, clear of those placed), and
    /// Entry and Any State theirs.
    pub fn lay_out(&mut self) {
        let mut taken: Vec<[f32; 2]> = self.states.iter().filter_map(|s| s.position).collect();
        let mut slot = 0usize;
        for s in self.states.iter_mut().filter(|s| s.position.is_none()) {
            let p = loop {
                let p = [(slot % 3) as f32 * 230.0, (slot / 3) as f32 * 90.0];
                slot += 1;
                let clear = taken
                    .iter()
                    .all(|t| (t[0] - p[0]).abs() >= NODE.x || (t[1] - p[1]).abs() >= NODE.y);
                if clear {
                    break p;
                }
            };
            taken.push(p);
            s.position = Some(p);
        }
        self.entry.get_or_insert(ENTRY_AT);
        self.any.get_or_insert(ANY_AT);
    }

    /// A new state at `at` (a blend tree's when `blend`), named "New State" (numbered if
    /// that's taken), the default one if there's none. Its index.
    pub fn add_state(&mut self, at: [f32; 2], blend: Option<BlendTree>) -> usize {
        let name = unique_name(self.states, "New State", None);
        if !self.states.iter().any(|s| s.name == *self.default_state) {
            self.default_state.clone_from(&name);
        }
        self.states.push(State {
            name,
            position: Some(at),
            blend,
            ..Default::default()
        });
        self.states.len() - 1
    }

    /// Removes state `i` and the transitions to and from it; the first state left becomes
    /// the default one if it was.
    pub fn remove_state(&mut self, i: usize) {
        if i >= self.states.len() {
            return;
        }
        let name = self.states.remove(i).name;
        self.transitions.retain(|t| t.from != name && t.to != name);
        if *self.default_state == name {
            *self.default_state = self
                .states
                .first()
                .map(|s| s.name.clone())
                .unwrap_or_default();
        }
    }

    /// Renames state `i` (numbered if another has the name), and the transitions and default
    /// state that name it.
    pub fn rename_state(&mut self, i: usize, name: &str) {
        let wanted = name.trim();
        let Some(old) = self.states.get(i).map(|s| s.name.clone()) else {
            return;
        };
        if wanted.is_empty() || wanted == old {
            return;
        }
        let new = unique_name(self.states, wanted, Some(i));
        for t in self.transitions.iter_mut() {
            if t.from == old {
                t.from.clone_from(&new);
            }
            if t.to == old {
                t.to.clone_from(&new);
            }
        }
        if *self.default_state == old {
            self.default_state.clone_from(&new);
        }
        self.states[i].name = new;
    }

    /// A transition from `from` (a state's name, or Any State) to state `to`: a quarter of a
    /// second's fade; from a state, at its end (until conditions are added). Its index.
    pub fn add_transition(&mut self, from: &str, to: &str) -> Option<usize> {
        let known = |n: &str| self.states.iter().any(|s| s.name == n);
        if !known(to) || (from != ANY_STATE && !known(from)) {
            return None;
        }
        self.transitions.push(Transition {
            from: from.to_owned(),
            to: to.to_owned(),
            duration: 0.25,
            exit_time: (from != ANY_STATE).then_some(1.0),
            ..Default::default()
        });
        Some(self.transitions.len() - 1)
    }
}

/// Where a new animation asset named after `name` goes: `Assets/Animations/<name>.<ext>`
/// (what a file name can't hold made `_`), numbered if that's taken.
pub fn new_animation_path(root: &Path, name: &str, ext: &str) -> PathBuf {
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
        "New".to_owned()
    } else {
        clean
    };
    let dir = root.join("Animations");
    let mut path = dir.join(format!("{clean}.{ext}"));
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{clean} {n}.{ext}"));
        n += 1;
    }
    path
}

/// A page with nothing to show yet: `text`, and a button `button` under it (if any). True
/// when it's clicked.
pub fn empty_page(ui: &mut Ui, text: &str, hint: &str, button: Option<&str>) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut clicked = false;
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(text).color(t.text_dim));
        if !hint.is_empty() {
            ui.add_space(2.0);
            ui.label(RichText::new(hint).size(11.5).color(t.text_faint));
        }
        if let Some(b) = button {
            ui.add_space(8.0);
            clicked = ui.button(b).clicked();
        }
    });
    clicked
}

/// How far `p` is from the segment `a`–`b`.
pub fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    (a + ab * t - p).length()
}

/// The segment from `a` to `b` moved `by` to its right: a transition and its way back side by
/// side.
fn beside(a: Pos2, b: Pos2, by: f32) -> (Pos2, Pos2) {
    let d = (b - a).normalized();
    let right = vec2(-d.y, d.x) * by;
    (a + right, b + right)
}

/// An arrow from `a` to `b`, its head halfway.
fn arrow(painter: &egui::Painter, a: Pos2, b: Pos2, color: Color32, zoom: f32, thick: bool) {
    let w = if thick { 3.0 } else { 2.0 } * zoom.max(0.6);
    painter.line_segment([a, b], Stroke::new(w, color));
    let d = (b - a).normalized();
    let n = vec2(-d.y, d.x);
    let mid = a + (b - a) * 0.5;
    let s = 7.0 * zoom.max(0.6);
    painter.add(egui::Shape::convex_polygon(
        vec![
            mid + d * s,
            mid - d * s + n * s * 0.8,
            mid - d * s - n * s * 0.8,
        ],
        color,
        Stroke::NONE,
    ));
}

/// What's selected in the graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Pick {
    #[default]
    None,
    Entry,
    Any,
    State(usize),
    Transition(usize),
}

/// What a box's menu asked.
enum Act {
    MakeTransition(String),
    SetDefault(usize),
    Delete(usize),
}

#[derive(Default)]
pub struct AnimatorGraph {
    pub open: bool,
    path: Option<PathBuf>,
    guid: String,
    controller: AnimatorController,
    /// When its file was last read or written.
    modified: Option<SystemTime>,
    layer: usize,
    pan: Vec2,
    zoom: f32,
    selected: Pick,
    /// A transition being made from a state (or Any State): the click on the next state ends
    /// it.
    wire: Option<String>,
    /// Where the canvas was right-clicked (graph units), for its menu.
    menu_at: Option<Pos2>,
    /// The selected state's name as it's typed (the state renamed when it's done).
    rename: Option<(usize, String)>,
    /// The view is to frame the whole graph (when opened, or with F).
    fit: bool,
    dirty: bool,
    /// Files it wrote, with what they held before: for the editor's undo.
    pub written: Vec<(PathBuf, Option<String>)>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl AnimatorGraph {
    /// Opens the controller in `path` (its GUID `guid`).
    pub fn open(&mut self, path: &Path, guid: &str) -> Result<(), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let controller =
            AnimatorController::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let same = self.path.as_deref() == Some(path);
        *self = AnimatorGraph {
            open: true,
            path: Some(path.to_owned()),
            guid: guid.to_owned(),
            controller,
            modified: modified(path),
            layer: if same { self.layer } else { 0 },
            pan: if same { self.pan } else { vec2(320.0, 120.0) },
            zoom: if same { self.zoom } else { 1.0 },
            written: std::mem::take(&mut self.written),
            fit: !same,
            ..Default::default()
        };
        if self.layer >= self.controller.layer_count() {
            self.layer = 0;
        }
        Ok(())
    }

    /// The controller's file, while one is open.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Its file (or a folder it's in) moved: it saves to where it went (`moved` gives that,
    /// for a path under what moved), not again at the old place with a new GUID.
    pub fn follow_move(&mut self, moved: &dyn Fn(&Path) -> Option<PathBuf>) {
        if let Some(p) = self.path.as_deref().and_then(moved) {
            self.path = Some(p);
        }
    }

    /// Its file (or a folder it's in) went to the trash: closed, so nothing writes it back.
    pub fn forget_deleted(&mut self, gone: &Path) {
        if self.path.as_deref().is_some_and(|p| p.starts_with(gone)) {
            self.path = None;
        }
    }

    /// No controller shown (the tab stays, with what to do instead).
    pub fn clear(&mut self) {
        *self = AnimatorGraph {
            open: self.open,
            written: std::mem::take(&mut self.written),
            ..Default::default()
        };
    }

    /// Its file read again if it changed on disk (and nothing here waits to be saved).
    fn reload_if_changed(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        if self.dirty || modified(&path) == self.modified {
            return;
        }
        self.modified = modified(&path);
        let parsed = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| AnimatorController::from_ron(&t).ok());
        if let Some(c) = parsed
            && c != self.controller
        {
            self.controller = c;
            if self.layer >= self.controller.layer_count() {
                self.layer = 0;
            }
            self.selected = Pick::None;
            self.rename = None;
            self.wire = None;
        }
    }

    /// The window. Returns the file when it was saved, and an error to show.
    /// Its tab's title: "Animator", and the controller's name.
    pub fn title(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_stem()).map_or_else(
            || "Animator".to_owned(),
            |n| format!("Animator · {}", n.to_string_lossy()),
        )
    }

    /// The tab's page in `ui`: the side, then the canvas. Returns the file when it was saved,
    /// and an error to show.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        ictx: &mut inspector::Context,
        live: Option<&LiveAnimator>,
    ) -> (Option<PathBuf>, Option<String>) {
        if !self.open {
            return (None, None);
        }
        let ctx = ui.ctx().clone();
        if !ctx.input(|i| i.pointer.any_down()) {
            self.reload_if_changed();
        }
        let t = Tokens::get(&ctx);
        let live = live.filter(|l| l.controller == self.guid);
        let mut changed = false;
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, 0.0, t.panel);
        let side = Rect::from_min_size(full.min, vec2(330.0, full.height()));
        let canvas = Rect::from_min_max(pos2(side.right() + 1.0, full.top()), full.max);
        ui.painter().vline(
            side.right() + 0.5,
            full.y_range(),
            Stroke::new(1.0, t.separator),
        );
        let mut side_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(side.shrink2(vec2(10.0, 8.0)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        egui::ScrollArea::vertical()
            .id_salt("animator-side")
            .show(&mut side_ui, |ui| changed |= self.side_ui(ui, ictx));
        let mut canvas_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(canvas)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        changed |= self.canvas_ui(&mut canvas_ui, live);
        ui.allocate_rect(full, Sense::hover());
        if changed {
            self.dirty = true;
        }
        // Saved once the mouse is released (not on every step of a drag).
        let mut saved = None;
        let mut error = None;
        if self.dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.dirty = false;
            if let Some(path) = &self.path {
                self.written
                    .push((path.clone(), std::fs::read_to_string(path).ok()));
                match umbara_assets::write_atomic(path, self.controller.to_ron()) {
                    Ok(()) => saved = Some(path.clone()),
                    Err(e) => error = Some(format!("{}: {e}", path.display())),
                }
                self.modified = modified(path);
            }
        }
        (saved, error)
    }

    /// The layer shown, the parameters, and what's selected.
    fn side_ui(&mut self, ui: &mut Ui, ictx: &mut inspector::Context) -> bool {
        let t = Tokens::get(ui.ctx());
        let before = self.controller.clone();
        let mut changed = false;
        // The layer.
        ui.label(RichText::new("Layer").font(theme::semibold(12.5)));
        let names: Vec<String> = std::iter::once("Base Layer".to_owned())
            .chain(self.controller.layers.iter().map(|l| l.name.clone()))
            .collect();
        ui.horizontal(|ui| {
            widgets::combo("animator-layer")
                .selected_text(names.get(self.layer).cloned().unwrap_or_default())
                .width(190.0)
                .show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        if ui.selectable_label(self.layer == i, n).clicked() && self.layer != i {
                            self.layer = i;
                            self.selected = Pick::None;
                            self.rename = None;
                            self.wire = None;
                        }
                    }
                });
            if crate::icons::small_button(ui, "plus", "Add a layer over the others").clicked() {
                let n = self.controller.layers.len() + 1;
                self.controller.layers.push(AnimatorLayer {
                    name: format!("Layer {n}"),
                    ..Default::default()
                });
                self.layer = n;
                self.selected = Pick::None;
            }
            if self.layer > 0 && crate::icons::small_button(ui, "x", "Remove this layer").clicked()
            {
                self.controller.layers.remove(self.layer - 1);
                self.layer = 0;
                self.selected = Pick::None;
            }
        });
        if let Some(l) = self
            .layer
            .checked_sub(1)
            .and_then(|i| self.controller.layers.get_mut(i))
        {
            inspector::row(ui, "Name", false, None, |ui| {
                ui.add(widgets::text_field(&mut l.name).desired_width(f32::INFINITY));
            });
            inspector::row(
                ui,
                "Weight",
                false,
                Some("How much its pose goes over what's under it, 0 to 1"),
                |ui| {
                    widgets::slider(ui, &mut l.weight, 0.0..=1.0, 2);
                },
            );
            let mut drop = None;
            for (k, m) in l.mask.iter_mut().enumerate() {
                ui.push_id(("mask", k), |ui| {
                    inspector::row(
                        ui,
                        "Mask",
                        false,
                        Some("A path it animates: it and what's under it (all when none)"),
                        |ui| {
                            ui.add(
                                widgets::text_field(m)
                                    .hint_text("Armature/Hips/Spine")
                                    .desired_width((ui.available_width() - 26.0).max(60.0)),
                            );
                            if crate::icons::small_button(ui, "x", "Remove the path").clicked() {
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
        }
        ui.separator();
        crate::animation_editor::parameters_ui(ui, &mut self.controller);
        ui.separator();
        let params: Vec<String> = self
            .controller
            .parameters
            .iter()
            .map(|p| p.name.clone())
            .collect();
        let floats: Vec<String> = self
            .controller
            .parameters
            .iter()
            .filter(|p| matches!(p.kind, ParameterKind::Float | ParameterKind::Int))
            .map(|p| p.name.clone())
            .collect();
        let selected = self.selected;
        let Some(mut m) = machine_mut(&mut self.controller, self.layer) else {
            return changed;
        };
        match selected {
            Pick::State(i) if i < m.states.len() => {
                ui.label(RichText::new("State").font(theme::semibold(12.5)));
                if !matches!(&self.rename, Some((k, _)) if *k == i) {
                    self.rename = Some((i, m.states[i].name.clone()));
                }
                let mut done = None;
                if let Some((_, name)) = &mut self.rename {
                    inspector::row(ui, "Name", false, None, |ui| {
                        let r = ui.add(widgets::text_field(name).desired_width(f32::INFINITY));
                        if r.lost_focus() {
                            done = Some(name.clone());
                        }
                    });
                }
                if let Some(n) = done {
                    m.rename_state(i, &n);
                    self.rename = None;
                }
                let is_default = *m.default_state == m.states[i].name;
                inspector::row(ui, "Default", false, Some("Where the layer starts"), |ui| {
                    if is_default {
                        ui.label(RichText::new("The default state").color(t.text_dim));
                    } else if ui.button("Set as Default").clicked() {
                        m.default_state.clone_from(&m.states[i].name);
                    }
                });
                crate::animation_editor::state_fields_ui(ui, &mut m.states[i], &floats, ictx);
                // Its way out.
                ui.add_space(6.0);
                ui.label(RichText::new("Transitions").strong());
                let me = m.states[i].name.clone();
                let mut pick = None;
                for (k, tr) in m.transitions.iter().enumerate() {
                    if tr.from != me {
                        continue;
                    }
                    let when = if tr.conditions.is_empty() {
                        match tr.exit_time {
                            Some(e) => format!("at {e:.2}"),
                            None => "at once".to_owned(),
                        }
                    } else {
                        format!("{} conditions", tr.conditions.len())
                    };
                    if ui
                        .selectable_label(false, format!("→ {}   ({when})", tr.to))
                        .clicked()
                    {
                        pick = Some(k);
                    }
                }
                if let Some(k) = pick {
                    self.selected = Pick::Transition(k);
                }
                if ui.button("Make Transition").clicked() {
                    self.wire = Some(me);
                }
            }
            Pick::Transition(i) if i < m.transitions.len() => {
                let tr = &mut m.transitions[i];
                ui.label(
                    RichText::new(format!("{} → {}", tr.from, tr.to)).font(theme::semibold(12.5)),
                );
                crate::animation_editor::transition_fields_ui(ui, tr, &params, &t);
                ui.add_space(6.0);
                if ui.button("Delete Transition").clicked() {
                    m.transitions.remove(i);
                    self.selected = Pick::None;
                }
            }
            Pick::Entry => {
                ui.label(RichText::new("Entry").font(theme::semibold(12.5)));
                ui.label(
                    RichText::new(
                        "Where the layer starts: its arrow points at the default state \
                         (right-click a state to make it the default).",
                    )
                    .color(t.text_dim),
                );
            }
            Pick::Any => {
                ui.label(RichText::new("Any State").font(theme::semibold(12.5)));
                ui.label(
                    RichText::new(
                        "Its transitions can happen from every state, as soon as their \
                         conditions hold: a hit, a death. Right-click it to make one.",
                    )
                    .color(t.text_dim),
                );
            }
            _ => {
                ui.label(
                    RichText::new(
                        "Select a state or a transition to edit it. Right-click the canvas to \
                         create a state, a state to make a transition from it.",
                    )
                    .color(t.text_faint),
                );
            }
        }
        changed |= self.controller != before;
        changed
    }

    /// The canvas: Entry, Any State and the states, the transitions between them, and what
    /// the pointer does to them.
    fn canvas_ui(&mut self, ui: &mut Ui, live: Option<&LiveAnimator>) -> bool {
        let t = Tokens::get(ui.ctx());
        let mut changed = false;
        if self.zoom <= 0.0 {
            self.zoom = 1.0;
        }
        let (area, bg) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, t.dock);
        let origin = area.min;
        // A grid that moves with the canvas.
        let step = 24.0 * self.zoom;
        if step > 6.0 {
            let p = self.pan * self.zoom;
            let off = vec2(p.x.rem_euclid(step), p.y.rem_euclid(step));
            let line = Stroke::new(1.0, t.separator.gamma_multiply(0.5));
            let mut x = area.left() + off.x;
            while x < area.right() {
                painter.vline(x, area.y_range(), line);
                x += step;
            }
            let mut y = area.top() + off.y;
            while y < area.bottom() {
                painter.hline(area.x_range(), y, line);
                y += step;
            }
        }
        // Pan and zoom.
        if bg.dragged_by(egui::PointerButton::Primary) || bg.dragged_by(egui::PointerButton::Middle)
        {
            self.pan += bg.drag_delta() / self.zoom;
        }
        if bg.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0
                && let Some(p) = ui.input(|i| i.pointer.hover_pos())
            {
                let before = (p - origin) / self.zoom - self.pan;
                self.zoom = (self.zoom * (1.0 + scroll * 0.0015)).clamp(0.3, 2.5);
                let after = (p - origin) / self.zoom - self.pan;
                self.pan += after - before;
            }
        }
        let live = live.and_then(|l| l.layers.get(self.layer));
        let layer = self.layer;
        let Some(mut m) = machine_mut(&mut self.controller, layer) else {
            self.layer = 0;
            return false;
        };
        m.lay_out();
        // F (over the canvas), or just opened: everything in view.
        if bg.hovered()
            && ui.memory(|mem| mem.focused().is_none())
            && ui.input(|i| i.key_pressed(egui::Key::F))
        {
            self.fit = true;
        }
        if std::mem::take(&mut self.fit) {
            let corners: Vec<Pos2> = [*m.entry, *m.any]
                .into_iter()
                .chain(m.states.iter().map(|s| s.position))
                .flatten()
                .flat_map(|p| [pos2(p[0], p[1]), pos2(p[0], p[1]) + NODE])
                .collect();
            let bounds = Rect::from_points(&corners);
            let room = bounds.size() + vec2(120.0, 120.0);
            self.zoom = (area.width() / room.x)
                .min(area.height() / room.y)
                .clamp(0.3, 1.0);
            self.pan = area.size() * 0.5 / self.zoom - bounds.center().to_vec2();
        }
        let (zoom, pan) = (self.zoom, self.pan);
        let to_screen = |p: [f32; 2]| origin + (vec2(p[0], p[1]) + pan) * zoom;
        let to_graph = |p: Pos2| ((p - origin) / zoom - pan).to_pos2();
        if bg.secondary_clicked() {
            self.menu_at = ui.input(|i| i.pointer.interact_pos()).map(to_graph);
        }
        // Where everything is.
        let size = NODE * zoom;
        let entry = Rect::from_min_size(to_screen(m.entry.unwrap_or(ENTRY_AT)), size);
        let any = Rect::from_min_size(to_screen(m.any.unwrap_or(ANY_AT)), size);
        let names: Vec<String> = m.states.iter().map(|s| s.name.clone()).collect();
        let boxes: Vec<Rect> = m
            .states
            .iter()
            .map(|s| Rect::from_min_size(to_screen(s.position.unwrap_or_default()), size))
            .collect();
        let rect_of = |name: &str| -> Option<Rect> {
            if name == ANY_STATE {
                return Some(any);
            }
            names.iter().position(|n| n == name).map(|i| boxes[i])
        };
        // Transitions, under the boxes: each side by side with its way back.
        let arrows: Vec<(usize, Pos2, Pos2)> = m
            .transitions
            .iter()
            .enumerate()
            .filter(|(_, tr)| tr.from != tr.to)
            .filter_map(|(i, tr)| {
                let (a, b) = (rect_of(&tr.from)?, rect_of(&tr.to)?);
                let (p, q) = beside(a.center(), b.center(), 5.0 * zoom);
                Some((i, p, q))
            })
            .collect();
        let default_color = Color32::from_rgb(214, 128, 52);
        if let Some(d) = rect_of(m.default_state.as_str()).filter(|_| !m.default_state.is_empty()) {
            arrow(
                &painter,
                entry.center(),
                d.center(),
                default_color.gamma_multiply(0.8),
                zoom,
                false,
            );
        }
        for (i, p, q) in &arrows {
            let on = self.selected == Pick::Transition(*i);
            arrow(
                &painter,
                *p,
                *q,
                if on { t.accent } else { t.text_dim },
                zoom,
                on,
            );
        }
        // The boxes.
        let font = egui::FontId::proportional(12.5 * zoom);
        let mut clicked: Option<Pick> = None;
        let mut moved: Option<(Pick, Vec2)> = None;
        let mut act: Option<Act> = None;
        let nodes: Vec<(Pick, Rect)> = [(Pick::Entry, entry), (Pick::Any, any)]
            .into_iter()
            .chain(boxes.iter().enumerate().map(|(i, r)| (Pick::State(i), *r)))
            .collect();
        for (pick, r) in &nodes {
            let (label, fill) = match pick {
                Pick::Entry => ("Entry", Color32::from_rgb(52, 112, 70)),
                Pick::Any => (ANY_STATE, Color32::from_rgb(44, 104, 124)),
                Pick::State(i) => (
                    names[*i].as_str(),
                    if names[*i] == *m.default_state {
                        Color32::from_rgb(150, 90, 40)
                    } else {
                        t.card
                    },
                ),
                _ => continue,
            };
            let resp = ui.interact(
                *r,
                ui.id().with(("animator-node", *pick)),
                Sense::click_and_drag(),
            );
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            if resp.dragged_by(egui::PointerButton::Primary) {
                moved = Some((*pick, resp.drag_delta() / zoom));
            }
            // A right-click selects it too: its menu and the panel beside act on the same box.
            if resp.clicked() || resp.drag_started() || resp.secondary_clicked() {
                clicked = Some(*pick);
            }
            resp.context_menu(|ui| {
                if let Pick::State(i) = pick {
                    if ui.button("Make Transition").clicked() {
                        act = Some(Act::MakeTransition(names[*i].clone()));
                        ui.close();
                    }
                    if ui.button("Set as Default State").clicked() {
                        act = Some(Act::SetDefault(*i));
                        ui.close();
                    }
                    if ui.button("Delete").clicked() {
                        act = Some(Act::Delete(*i));
                        ui.close();
                    }
                } else if *pick == Pick::Any {
                    if ui.button("Make Transition").clicked() {
                        act = Some(Act::MakeTransition(ANY_STATE.to_owned()));
                        ui.close();
                    }
                } else {
                    ui.label("Points at the default state");
                }
            });
            if !r.intersects(area) {
                continue;
            }
            let selected = self.selected == *pick;
            let radius = 6.0 * zoom;
            painter.rect_filled(*r, radius, fill);
            // As the game plays: the state it's in, how far through, and the one it fades
            // from.
            if let (Pick::State(i), Some(l)) = (pick, live) {
                if l.state == names[*i] {
                    let bar = Rect::from_min_size(
                        pos2(r.left(), r.bottom() - 4.0 * zoom),
                        vec2(r.width() * l.progress.clamp(0.0, 1.0), 4.0 * zoom),
                    );
                    painter.rect_filled(bar, 2.0 * zoom, t.accent);
                    painter.rect_stroke(
                        *r,
                        radius,
                        Stroke::new(2.0, t.accent),
                        egui::StrokeKind::Inside,
                    );
                } else if l.from.as_deref() == Some(names[*i].as_str()) {
                    painter.rect_stroke(
                        *r,
                        radius,
                        Stroke::new(2.0, t.accent.gamma_multiply(0.5)),
                        egui::StrokeKind::Inside,
                    );
                }
            }
            painter.rect_stroke(
                *r,
                radius,
                Stroke::new(
                    if selected { 2.0 } else { 1.0 },
                    if selected { t.text } else { t.separator },
                ),
                egui::StrokeKind::Inside,
            );
            painter.text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                label,
                font.clone(),
                t.text,
            );
        }
        // The arrow being drawn, to the pointer.
        let pointer = ui.input(|i| i.pointer.hover_pos());
        if let (Some(from), Some(p)) = (self.wire.as_deref().and_then(rect_of), pointer) {
            arrow(&painter, from.center(), p, t.text, zoom, false);
        }
        // What was asked.
        if let Some((pick, d)) = moved {
            let shift = |p: &mut Option<[f32; 2]>| {
                if let Some(p) = p {
                    p[0] += d.x;
                    p[1] += d.y;
                }
            };
            match pick {
                Pick::Entry => shift(&mut *m.entry),
                Pick::Any => shift(&mut *m.any),
                Pick::State(i) => shift(&mut m.states[i].position),
                _ => {}
            }
            changed = true;
        }
        match act {
            Some(Act::MakeTransition(from)) => self.wire = Some(from),
            Some(Act::SetDefault(i)) => {
                m.default_state.clone_from(&names[i]);
                changed = true;
            }
            Some(Act::Delete(i)) => {
                m.remove_state(i);
                self.selected = Pick::None;
                self.rename = None;
                changed = true;
            }
            None => {}
        }
        if let Some(pick) = clicked {
            match (self.wire.take(), pick) {
                // Making a transition: to the state clicked.
                (Some(from), Pick::State(i)) => {
                    if let Some(k) = m.add_transition(&from, &names[i]) {
                        self.selected = Pick::Transition(k);
                        changed = true;
                    }
                }
                (Some(_), _) => {}
                (None, p) => {
                    if self.selected != p {
                        self.rename = None;
                    }
                    self.selected = p;
                }
            }
        } else if bg.clicked() {
            // An arrow near the click, or nothing.
            self.wire = None;
            self.rename = None;
            let at = ui.input(|i| i.pointer.interact_pos());
            self.selected = at
                .and_then(|at| {
                    arrows
                        .iter()
                        .map(|(i, p, q)| (*i, distance_to_segment(at, *p, *q)))
                        .filter(|(_, d)| *d < 6.0)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                })
                .map_or(Pick::None, |(i, _)| Pick::Transition(i));
        }
        // The canvas's menu: new states.
        let mut create: Option<bool> = None;
        bg.context_menu(|ui| {
            if ui.button("Create State").clicked() {
                create = Some(false);
                ui.close();
            }
            if ui.button("Create Blend Tree State").clicked() {
                create = Some(true);
                ui.close();
            }
        });
        if let Some(blend) = create {
            let at = self.menu_at.unwrap_or(Pos2::ZERO);
            let tree = blend.then(BlendTree::default);
            let i = m.add_state([at.x, at.y], tree);
            self.selected = Pick::State(i);
            self.rename = None;
            changed = true;
        }
        // Escape stops making a transition; Delete removes what's selected.
        let typing = ui.memory(|mem| mem.focused().is_some());
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.wire = None;
        }
        // Only over the graph: the key is the whole window's (deleting an entity in the
        // Hierarchy took the state with it).
        if !typing
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
            && ui.rect_contains_pointer(area)
        {
            match self.selected {
                Pick::State(i) => {
                    m.remove_state(i);
                    changed = true;
                }
                Pick::Transition(i) if i < m.transitions.len() => {
                    m.transitions.remove(i);
                    changed = true;
                }
                _ => {}
            }
            self.selected = Pick::None;
            self.rename = None;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller() -> AnimatorController {
        AnimatorController {
            states: ["Idle", "Walk", "Run"]
                .iter()
                .map(|n| State {
                    name: (*n).to_owned(),
                    ..Default::default()
                })
                .collect(),
            default_state: "Idle".into(),
            ..Default::default()
        }
    }

    /// States without a place get one, clear of each other and of those placed; Entry and
    /// Any State theirs at the left.
    #[test]
    fn states_are_laid_out_clear_of_each_other() {
        let mut c = controller();
        c.states[1].position = Some([0.0, 0.0]);
        let Some(mut m) = machine_mut(&mut c, 0) else {
            unreachable!("the base layer is there");
        };
        m.lay_out();
        let at: Vec<[f32; 2]> = m.states.iter().filter_map(|s| s.position).collect();
        assert_eq!(at.len(), 3);
        for (i, a) in at.iter().enumerate() {
            for b in &at[i + 1..] {
                assert!(
                    (a[0] - b[0]).abs() >= NODE.x || (a[1] - b[1]).abs() >= NODE.y,
                    "{a:?} and {b:?} overlap"
                );
            }
        }
        assert_eq!((*m.entry, *m.any), (Some(ENTRY_AT), Some(ANY_AT)));
    }

    /// Transitions go between states (or from Any State), a state's at its end; renaming a
    /// state renames them and the default; removing it takes them away.
    #[test]
    fn states_and_transitions_are_edited_together() {
        let mut c = controller();
        let Some(mut m) = machine_mut(&mut c, 0) else {
            unreachable!("the base layer is there");
        };
        assert_eq!(m.add_transition("Idle", "Walk"), Some(0));
        assert_eq!(m.add_transition(ANY_STATE, "Run"), Some(1));
        assert_eq!(m.add_transition("Idle", "Nowhere"), None);
        assert_eq!(m.transitions[0].exit_time, Some(1.0));
        assert_eq!(m.transitions[1].exit_time, None);
        m.rename_state(0, "Rest");
        assert_eq!(m.transitions[0].from, "Rest");
        assert_eq!(*m.default_state, "Rest");
        // Taken names are numbered.
        m.rename_state(1, "Run");
        assert_eq!(m.states[1].name, "Run 1");
        assert_eq!(m.transitions[0].to, "Run 1");
        let i = m.add_state([10.0, 20.0], None);
        assert_eq!(m.states[i].name, "New State");
        assert_eq!(m.add_state([0.0, 0.0], None), i + 1);
        assert_eq!(m.states[i + 1].name, "New State 1");
        m.remove_state(0);
        assert_eq!(*m.default_state, "Run 1");
        assert_eq!(m.transitions.len(), 1, "Idle's transition went with it");
        assert_eq!(m.transitions[0].from, ANY_STATE);
    }

    /// A click picks the arrow it's on; a transition and its way back lie side by side.
    #[test]
    fn arrows_are_picked_where_they_are() {
        let (a, b) = (pos2(0.0, 0.0), pos2(100.0, 0.0));
        assert!(distance_to_segment(pos2(50.0, 3.0), a, b) < 3.5);
        assert!(distance_to_segment(pos2(130.0, 0.0), a, b) >= 30.0);
        let (p, _) = beside(a, b, 5.0);
        let (q, _) = beside(b, a, 5.0);
        assert!((p.y - q.y).abs() > 9.0, "side by side: {p:?} {q:?}");
    }

    /// New clips and controllers go in Assets/Animations, named after their entity (as a
    /// file can be named), numbered past those there.
    #[test]
    fn new_animations_are_named_after_their_entity() {
        let root = std::env::temp_dir().join(format!("umbara-anim-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let first = new_animation_path(&root, "Door: Left/Top", "uanim");
        assert_eq!(first, root.join("Animations").join("Door_ Left_Top.uanim"));
        let _ = std::fs::create_dir_all(root.join("Animations"));
        let _ = std::fs::write(&first, "()");
        assert_eq!(
            new_animation_path(&root, "Door: Left/Top", "uanim"),
            root.join("Animations").join("Door_ Left_Top 1.uanim")
        );
        assert_eq!(
            new_animation_path(&root, "  ", "uanimator"),
            root.join("Animations").join("New.uanimator")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Layers have their own machine; a layer past the last has none.
    #[test]
    fn each_layer_has_its_machine() {
        let mut c = controller();
        c.layers.push(AnimatorLayer::default());
        let Some(mut m) = machine_mut(&mut c, 1) else {
            unreachable!("the layer is there");
        };
        m.add_state([0.0, 0.0], None);
        assert_eq!(c.layers[0].states.len(), 1);
        assert_eq!(c.layers[0].default_state, "New State");
        assert!(machine_mut(&mut c, 2).is_none());
    }
}
