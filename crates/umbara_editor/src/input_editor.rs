//! The Input Actions window: action maps on the left, the selected map's actions
//! and their bindings in the middle, and what is selected on the right (an action's type and
//! interaction; a binding's controls, control scheme and processors). "Listen" takes the next
//! key, mouse button or gamepad control pressed. Every change is saved to the `.uinput` file.

use std::path::{Path, PathBuf};

use egui::{RichText, Ui, vec2};
use umbara_script::actions::{GAMEPAD, KEYBOARD_MOUSE};
use umbara_script::{
    ActionKind, ActionMap, Binding, Input, InputAction, InputActions, Interaction, Processor,
    Source, display_name,
};

use crate::icons;
use crate::theme::{self, Tokens};
use crate::widgets;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sel {
    None,
    Action(usize),
    Binding(usize, usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Listen {
    action: usize,
    binding: usize,
    part: &'static str,
}

pub struct InputEditor {
    pub open: bool,
    path: Option<PathBuf>,
    data: InputActions,
    map: usize,
    sel: Sel,
    listening: Option<Listen>,
    /// Files it wrote, with what they held before: for the editor's undo.
    pub written: Vec<(PathBuf, Option<String>)>,
}

impl Default for InputEditor {
    fn default() -> Self {
        InputEditor {
            open: false,
            path: None,
            data: InputActions::default(),
            map: 0,
            sel: Sel::None,
            listening: None,
            written: Vec::new(),
        }
    }
}

/// Controls offered in a binding's path menu (any path can also be typed).
const CONTROLS: [(&str, &[&str]); 3] = [
    (
        "Keyboard",
        &[
            "space",
            "enter",
            "escape",
            "tab",
            "leftShift",
            "leftCtrl",
            "leftAlt",
            "upArrow",
            "downArrow",
            "leftArrow",
            "rightArrow",
            "w",
            "a",
            "s",
            "d",
            "e",
            "q",
            "r",
            "f",
            "digit1",
            "digit2",
            "digit3",
            "digit4",
        ],
    ),
    (
        "Mouse",
        &[
            "leftButton",
            "rightButton",
            "middleButton",
            "delta",
            "scroll",
        ],
    ),
    (
        "Gamepad",
        &[
            "buttonSouth",
            "buttonEast",
            "buttonWest",
            "buttonNorth",
            "leftShoulder",
            "rightShoulder",
            "leftTrigger",
            "rightTrigger",
            "start",
            "select",
            "leftStick",
            "rightStick",
            "leftStick/x",
            "leftStick/y",
            "rightStick/x",
            "rightStick/y",
            "leftStickPress",
            "rightStickPress",
            "dpad",
            "dpad/up",
            "dpad/down",
            "dpad/left",
            "dpad/right",
        ],
    ),
];

/// A binding as a line of the actions list.
fn describe(b: &Binding) -> String {
    match &b.source {
        Source::Control(p) => display_name(p),
        Source::Axis { negative, positive } => {
            format!(
                "1D Axis ({} / {})",
                display_name(negative),
                display_name(positive)
            )
        }
        Source::Vector {
            up,
            down,
            left,
            right,
        } => {
            let names = [up, left, down, right].map(|p| display_name(p));
            let keys = if names.iter().all(|n| n.ends_with(" Arrow")) {
                "Arrows".to_owned()
            } else if names.iter().all(|n| n.chars().count() == 1) {
                names.concat()
            } else {
                names.join(" / ")
            };
            format!("2D Vector ({keys})")
        }
    }
}

impl InputEditor {
    /// Opens the `.uinput` at `path`.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.data =
            InputActions::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        self.path = Some(path.to_owned());
        self.map = 0;
        self.sel = Sel::None;
        self.listening = None;
        self.open = true;
        Ok(())
    }

    fn save(&mut self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let text = self.data.to_ron()?;
        self.written
            .push((path.clone(), std::fs::read_to_string(path).ok()));
        umbara_assets::write_atomic(path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The open file, while one is.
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

    /// Reads the open file again (after an undo wrote it), keeping the map shown.
    pub fn reload(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.data =
            InputActions::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        self.sel = Sel::None;
        self.listening = None;
        Ok(())
    }

    /// The window. `pressed` is what was pressed this frame (keys, mouse buttons and
    /// gamepads), for Listen. Returns an error to report.
    pub fn ui(&mut self, ctx: &egui::Context, pressed: &Input) -> Option<String> {
        if !self.open {
            return None;
        }
        let t = Tokens::get(ctx);
        let mut changed = false;
        let mut open = true;
        let title = self.path.as_ref().and_then(|p| p.file_stem()).map_or_else(
            || "Input Actions".to_owned(),
            |n| format!("Input Actions · {}", n.to_string_lossy()),
        );

        // Listening: the next control pressed becomes the path; Escape gives up.
        if let Some(l) = self.listening.clone() {
            if pressed.key("escape", umbara_script::Phase::Pressed) {
                self.listening = None;
            } else if let Some(path) = pressed.first_pressed() {
                if let Some(b) = self
                    .data
                    .maps
                    .get_mut(self.map)
                    .and_then(|m| m.actions.get_mut(l.action))
                    .and_then(|a| a.bindings.get_mut(l.binding))
                    && let Some(slot) = b.source.part_mut(l.part)
                {
                    *slot = path;
                    changed = true;
                }
                self.listening = None;
            }
            ctx.request_repaint();
        }

        egui::Window::new(title)
            .id(egui::Id::new("input-actions"))
            // In the middle of the editor, not over its panels' corner.
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .default_size(vec2(900.0, 480.0))
            .collapsible(false)
            .show(ctx, |ui| {
                ui.set_min_size(vec2(860.0, 420.0));
                ui.columns(3, |cols| {
                    changed |= self.maps_ui(&mut cols[0], &t);
                    changed |= self.actions_ui(&mut cols[1], &t);
                    changed |= self.properties_ui(&mut cols[2], &t);
                });
            });
        crate::widgets::close_hover(ctx, egui::Id::new("input-actions"));
        self.open = open;
        if !open {
            self.listening = None;
        }
        if changed {
            return self.save().err();
        }
        None
    }

    fn header(ui: &mut Ui, title: &str) -> bool {
        let mut add = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).font(theme::semibold(13.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                add = icons::small_button(ui, "plus", "Add").clicked();
            });
        });
        ui.separator();
        add
    }

    fn maps_ui(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let mut changed = false;
        if Self::header(ui, "Action Maps") {
            self.data.maps.push(ActionMap {
                name: format!("Map {}", self.data.maps.len() + 1),
                enabled: true,
                actions: Vec::new(),
            });
            self.map = self.data.maps.len() - 1;
            self.sel = Sel::None;
            changed = true;
        }
        for (i, m) in self.data.maps.iter().enumerate() {
            let mut text = RichText::new(&m.name);
            if !m.enabled {
                // Off until a script turns it on.
                text = text.color(t.text_faint);
            }
            if ui
                .selectable_label(i == self.map, text)
                .on_hover_text("Its name and whether it's on are in Properties")
                .clicked()
            {
                self.map = i;
                self.sel = Sel::None;
            }
        }
        if self.data.maps.is_empty() {
            ui.label(RichText::new("No maps yet").color(t.text_faint));
        }
        // The whole game's gamepad dead zones.
        ui.add_space(16.0);
        ui.label(RichText::new("Gamepad").font(theme::semibold(13.0)));
        ui.separator();
        let zones = &mut self.data.dead_zones;
        egui::Grid::new("dead-zones").num_columns(2).show(ui, |ui| {
            for (label, value, tip) in [
                (
                    "Stick Dead Zone",
                    &mut zones.stick,
                    "How far a stick moves before it counts (0 to 0.9): sticks never rest                      exactly centred. Past it, the push is stretched to reach 1.",
                ),
                (
                    "Trigger Dead Zone",
                    &mut zones.trigger,
                    "How far a trigger is pressed before it counts (0 to 0.9): some rest                      above 0. Past it, the press is stretched to reach 1.",
                ),
            ] {
                ui.label(label).on_hover_text(tip);
                changed |= crate::number::number(
                    ui,
                    value,
                    crate::number::NumberOpts {
                        speed: 0.01,
                        range: Some((0.0, 0.9)),
                        width: Some(80.0),
                        ..Default::default()
                    },
                )
                .changed();
                ui.end_row();
            }
        });
        changed
    }

    fn actions_ui(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let mut changed = false;
        let add = Self::header(ui, "Actions");
        let Some(map) = self.data.maps.get_mut(self.map) else {
            return false;
        };
        if add {
            map.actions.push(InputAction {
                name: format!("Action {}", map.actions.len() + 1),
                kind: ActionKind::Button,
                interaction: Interaction::Press,
                bindings: Vec::new(),
            });
            self.sel = Sel::Action(map.actions.len() - 1);
            changed = true;
        }
        egui::ScrollArea::vertical()
            .id_salt("input-actions-list")
            .show(ui, |ui| {
                for (ai, a) in map.actions.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let on = self.sel == Sel::Action(ai);
                        let kind = match a.kind {
                            ActionKind::Button => "Button",
                            ActionKind::Axis => "Axis",
                            ActionKind::Vector2 => "Vector 2",
                        };
                        let label = RichText::new(&a.name).strong();
                        if ui.selectable_label(on, label).clicked() {
                            self.sel = Sel::Action(ai);
                        }
                        ui.label(RichText::new(kind).size(11.0).color(t.text_faint));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let resp = icons::small_button(ui, "plus", "Add a binding");
                            egui::Popup::menu(&resp)
                                .style(theme::menu_style)
                                .show(|ui| {
                                    let mut add = |b: Binding| {
                                        a.bindings.push(b);
                                        self.sel = Sel::Binding(ai, a.bindings.len() - 1);
                                        changed = true;
                                    };
                                    if ui.button("Add Binding").clicked() {
                                        add(Binding::control(""));
                                    }
                                    if ui.button("Add 1D Axis (two keys)").clicked() {
                                        add(Binding {
                                            source: Source::Axis {
                                                negative: "<Keyboard>/a".into(),
                                                positive: "<Keyboard>/d".into(),
                                            },
                                            processors: Vec::new(),
                                            scheme: KEYBOARD_MOUSE.into(),
                                        });
                                    }
                                    if ui.button("Add 2D Vector (WASD)").clicked() {
                                        add(Binding {
                                            source: Source::Vector {
                                                up: "<Keyboard>/w".into(),
                                                down: "<Keyboard>/s".into(),
                                                left: "<Keyboard>/a".into(),
                                                right: "<Keyboard>/d".into(),
                                            },
                                            processors: vec![Processor::Normalize],
                                            scheme: KEYBOARD_MOUSE.into(),
                                        });
                                    }
                                });
                        });
                    });
                    for (bi, b) in a.bindings.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add_space(18.0);
                            let on = self.sel == Sel::Binding(ai, bi);
                            let text = if matches!(&b.source, Source::Control(p) if p.is_empty()) {
                                RichText::new("<No Binding>").color(t.warning)
                            } else {
                                RichText::new(describe(b)).color(t.text_dim)
                            };
                            if ui.selectable_label(on, text).clicked() {
                                self.sel = Sel::Binding(ai, bi);
                            }
                        });
                    }
                    ui.add_space(4.0);
                }
            });
        changed
    }

    fn properties_ui(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let mut changed = false;
        ui.label(RichText::new("Properties").font(theme::semibold(13.0)));
        ui.separator();
        let map_index = self.map;
        let Some(map) = self.data.maps.get_mut(map_index) else {
            return false;
        };
        match self.sel {
            // The map itself.
            Sel::None => {
                egui::Grid::new("map-props").num_columns(2).show(ui, |ui| {
                    ui.label("Map");
                    changed |= ui.add(widgets::text_field(&mut map.name)).changed();
                    ui.end_row();
                    ui.label("On at start");
                    changed |= ui
                        .checkbox(&mut map.enabled, "")
                        .on_hover_text("Off, scripts turn it on with Input.enable_map")
                        .changed();
                    ui.end_row();
                });
                ui.add_space(10.0);
                if ui.button("Delete Map").clicked() {
                    self.data.maps.remove(map_index);
                    self.map = 0;
                    return true;
                }
            }
            Sel::Action(ai) => {
                let Some(a) = map.actions.get_mut(ai) else {
                    return false;
                };
                egui::Grid::new("action-props")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label("Name");
                        changed |= ui.add(widgets::text_field(&mut a.name)).changed();
                        ui.end_row();
                        ui.label("Action Type");
                        widgets::combo("action-kind")
                            .selected_text(format!("{:?}", a.kind))
                            .show_ui(ui, |ui| {
                                for k in [ActionKind::Button, ActionKind::Axis, ActionKind::Vector2]
                                {
                                    changed |= ui
                                        .selectable_value(&mut a.kind, k, format!("{k:?}"))
                                        .changed();
                                }
                            });
                        ui.end_row();
                        ui.label("Interaction");
                        let name = match a.interaction {
                            Interaction::Press => "Press",
                            Interaction::Hold { .. } => "Hold",
                            Interaction::Tap { .. } => "Tap",
                            Interaction::MultiTap { .. } => "Multi Tap",
                        };
                        widgets::combo("action-interaction")
                            .selected_text(name)
                            .show_ui(ui, |ui| {
                                for (label, i) in [
                                    ("Press", Interaction::Press),
                                    ("Hold", Interaction::Hold { duration: 0.4 }),
                                    ("Tap", Interaction::Tap { max_duration: 0.2 }),
                                    (
                                        "Multi Tap",
                                        Interaction::MultiTap {
                                            count: 2,
                                            max_gap: 0.75,
                                        },
                                    ),
                                ] {
                                    if ui.selectable_label(name == label, label).clicked() {
                                        a.interaction = i;
                                        changed = true;
                                    }
                                }
                            });
                        ui.end_row();
                        match &mut a.interaction {
                            Interaction::Hold { duration } => {
                                ui.label("Hold Time");
                                ui.add_space(0.0);
                                changed |= crate::number::number(
                                    ui,
                                    duration,
                                    crate::number::NumberOpts {
                                        speed: 0.01,
                                        range: Some((0.0, 10.0)),
                                        suffix: " s",
                                        width: Some(80.0),
                                        ..Default::default()
                                    },
                                )
                                .changed();
                                ui.end_row();
                            }
                            Interaction::Tap { max_duration } => {
                                ui.label("Max Tap Duration");
                                ui.add_space(0.0);
                                changed |= crate::number::number(
                                    ui,
                                    max_duration,
                                    crate::number::NumberOpts {
                                        speed: 0.01,
                                        range: Some((0.0, 5.0)),
                                        suffix: " s",
                                        width: Some(80.0),
                                        ..Default::default()
                                    },
                                )
                                .changed();
                                ui.end_row();
                            }
                            Interaction::MultiTap { count, max_gap } => {
                                ui.label("Tap Count");
                                changed |= crate::number::number(
                                    ui,
                                    count,
                                    crate::number::NumberOpts {
                                        speed: 0.1,
                                        range: Some((1.0, 10.0)),
                                        width: Some(80.0),
                                        ..Default::default()
                                    },
                                )
                                .changed();
                                ui.end_row();
                                ui.label("Max Gap");
                                ui.add_space(0.0);
                                changed |= crate::number::number(
                                    ui,
                                    max_gap,
                                    crate::number::NumberOpts {
                                        speed: 0.01,
                                        range: Some((0.0, 5.0)),
                                        suffix: " s",
                                        width: Some(80.0),
                                        ..Default::default()
                                    },
                                )
                                .changed();
                                ui.end_row();
                            }
                            Interaction::Press => {}
                        }
                    });
                ui.add_space(10.0);
                if ui.button("Delete Action").clicked() {
                    map.actions.remove(ai);
                    self.sel = Sel::None;
                    changed = true;
                }
            }
            Sel::Binding(ai, bi) => {
                let Some(b) = map.actions.get_mut(ai).and_then(|a| a.bindings.get_mut(bi)) else {
                    return false;
                };
                let parts: Vec<&'static str> = b.source.parts().iter().map(|(p, _)| *p).collect();
                for part in parts {
                    let label = if part.is_empty() {
                        "Path".to_owned()
                    } else {
                        crate::widgets::field_label(part)
                    };
                    ui.label(RichText::new(label).color(t.text_dim));
                    let listening = self
                        .listening
                        .as_ref()
                        .is_some_and(|l| l.action == ai && l.binding == bi && l.part == part);
                    ui.horizontal(|ui| {
                        if let Some(path) = b.source.part_mut(part) {
                            changed |= ui
                                .add(widgets::text_field(path).desired_width(170.0))
                                .changed();
                            let resp = icons::small_button(ui, "chevron-down", "Pick a control");
                            egui::Popup::menu(&resp)
                                .style(theme::menu_style)
                                .show(|ui| {
                                    for (device, controls) in CONTROLS {
                                        ui.menu_button(device, |ui| {
                                            for c in controls {
                                                let p = format!("<{device}>/{c}");
                                                if ui.button(display_name(&p)).clicked() {
                                                    *path = p;
                                                    changed = true;
                                                }
                                            }
                                        });
                                    }
                                });
                        }
                        let text = if listening {
                            "Press a control…"
                        } else {
                            "Listen"
                        };
                        if ui.selectable_label(listening, text).clicked() {
                            self.listening = if listening {
                                None
                            } else {
                                Some(Listen {
                                    action: ai,
                                    binding: bi,
                                    part,
                                })
                            };
                        }
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Control Scheme");
                    let shown = if b.scheme.is_empty() {
                        "Any"
                    } else {
                        b.scheme.as_str()
                    };
                    widgets::combo("binding-scheme")
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            for s in ["", KEYBOARD_MOUSE, GAMEPAD] {
                                let label = if s.is_empty() { "Any" } else { s };
                                if ui.selectable_label(b.scheme == s, label).clicked() {
                                    s.clone_into(&mut b.scheme);
                                    changed = true;
                                }
                            }
                        });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Processors").color(t.text_dim));
                    let resp = icons::small_button(ui, "plus", "Add a processor");
                    egui::Popup::menu(&resp)
                        .style(theme::menu_style)
                        .show(|ui| {
                            for (label, p) in [
                                ("Dead Zone", Processor::DeadZone(0.15)),
                                ("Invert", Processor::Invert),
                                ("Invert X", Processor::InvertX),
                                ("Invert Y", Processor::InvertY),
                                ("Scale", Processor::Scale(1.0)),
                                ("Normalize", Processor::Normalize),
                                ("Clamp", Processor::Clamp(-1.0, 1.0)),
                            ] {
                                if ui.button(label).clicked() {
                                    b.processors.push(p);
                                    changed = true;
                                }
                            }
                        });
                });
                let mut remove = None;
                for (i, p) in b.processors.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        match p {
                            Processor::DeadZone(v) => {
                                ui.label("Dead Zone");
                                ui.add_space(0.0);
                                changed |= crate::number::number(
                                    ui,
                                    v,
                                    crate::number::NumberOpts {
                                        speed: 0.01,
                                        range: Some((0.0, 0.95)),
                                        width: Some(80.0),
                                        ..Default::default()
                                    },
                                )
                                .changed();
                            }
                            Processor::Scale(v) => {
                                ui.label("Scale");
                                changed |= crate::number::number(
                                    ui,
                                    v,
                                    crate::number::NumberOpts {
                                        speed: 0.01,
                                        width: Some(80.0),
                                        ..Default::default()
                                    },
                                )
                                .changed();
                            }
                            Processor::Clamp(lo, hi) => {
                                ui.label("Clamp");
                                changed |= crate::number::number(
                                    ui,
                                    lo,
                                    crate::number::NumberOpts {
                                        speed: 0.01,
                                        width: Some(80.0),
                                        ..Default::default()
                                    },
                                )
                                .changed();
                                changed |= crate::number::number(
                                    ui,
                                    hi,
                                    crate::number::NumberOpts {
                                        speed: 0.01,
                                        width: Some(80.0),
                                        ..Default::default()
                                    },
                                )
                                .changed();
                            }
                            other => {
                                ui.label(format!("{other:?}"));
                            }
                        }
                        if icons::small_button(ui, "x", "Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    b.processors.remove(i);
                    changed = true;
                }
                ui.add_space(10.0);
                if ui.button("Delete Binding").clicked() {
                    if let Some(a) = map.actions.get_mut(ai) {
                        a.bindings.remove(bi);
                    }
                    self.sel = Sel::Action(ai);
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_read_well_in_the_list() {
        let a = InputActions::default();
        let jump = &a.maps[0].actions[2];
        assert_eq!(describe(&jump.bindings[0]), "Space");
        let mv = &a.maps[0].actions[0];
        assert_eq!(describe(&mv.bindings[0]), "2D Vector (WASD)");
        assert_eq!(describe(&mv.bindings[1]), "2D Vector (Arrows)");
    }

    #[test]
    fn opening_and_saving_keeps_the_asset() {
        let dir = std::env::temp_dir().join(format!("umbara-inputedit-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("Input.uinput");
        let _ = std::fs::write(&path, InputActions::default().to_ron().unwrap_or_default());
        let mut ed = InputEditor::default();
        assert!(ed.open(&path).is_ok());
        ed.data.maps[0].actions[2].name = "Leap".into();
        assert!(ed.save().is_ok());
        let again = std::fs::read_to_string(&path).map(|t| InputActions::from_ron(&t));
        assert!(again.is_ok_and(|a| a.is_ok_and(|a| a.maps[0].actions[2].name == "Leap")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod undo_tests {
    use super::*;

    /// Saving notes what the file held (for undo); after an undo writes the file, reloading
    /// shows it.
    #[test]
    fn saves_are_noted_and_files_read_again() {
        let dir = std::env::temp_dir().join(format!("umbara-input-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("Game.uinput");
        let first = InputActions::default().to_ron().unwrap_or_default();
        let _ = std::fs::write(&path, &first);
        let mut ed = InputEditor::default();
        assert!(ed.open(&path).is_ok());
        assert!(ed.save().is_ok());
        assert_eq!(ed.written, [(path.clone(), Some(first.clone()))]);
        let mut other = InputActions::default();
        other.maps.clear();
        let _ = std::fs::write(&path, other.to_ron().unwrap_or_default());
        assert!(ed.reload().is_ok());
        assert!(ed.data.maps.is_empty(), "read again");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
