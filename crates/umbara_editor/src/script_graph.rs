//! The visual script editor: a window with a canvas of nodes, the script's fields, its code
//! before and after them, whether it compiles, and the selected node's settings.
//!
//! - White links are the flow (what runs next, from an event), coloured ones carry values.
//! - Drag from an output to an input to link them (a flow output to a node's flow input);
//!   drag a linked input away to unlink it; Alt-click a pin to unlink everything on it.
//! - Right-click the canvas, press Space, or drop a link on the empty canvas to add a node:
//!   type to search (dropping a link offers only the nodes it can go into, and links it).
//! - Drag a node's title to move it, click to select it; Delete removes it, F frames them all.
//! - Drag the empty canvas (or with the middle button) to pan; scroll to zoom.
//!
//! Changes are saved when the mouse is released; the script is compiled to Luau as the game
//! reads it, so a playing game takes the change at once.

use std::path::{Path, PathBuf};

use egui::{Color32, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use umbara_script::visual::catalog::{Builtin, NodeDef, Shape as DefShape, catalog};
use umbara_script::visual::layout::{CHAR, HEADER, LINE, ROW, code_lines, note_height, size};
use umbara_script::visual::{Field, Node, ScriptGraph, fits};

use crate::theme::{self, Tokens};
use crate::widgets;

const PORT_R: f32 = 5.0;

/// The node search: where it adds, what it's filtered by, and the link it was opened from.
struct Palette {
    /// Where the node goes (graph space).
    at: Pos2,
    /// Where it's shown (screen).
    screen: Pos2,
    filter: String,
    /// A link dropped on the canvas: the node's output (or flow) it comes from.
    from: Option<(u32, String)>,
    focused: bool,
}

/// A node the search offers: its title, its kind, its category, and settings it starts with
/// (a field's name).
type Entry = (String, String, String, Vec<(String, String)>);

/// What compiling the graph said: its Luau, or what's wrong (by node; 0 for the graph).
#[derive(Clone)]
struct Status {
    code: String,
    errors: Vec<(u32, String)>,
}

#[derive(Default)]
pub struct ScriptGraphEditor {
    pub open: bool,
    path: Option<PathBuf>,
    graph: ScriptGraph,
    pan: Vec2,
    zoom: f32,
    selected: Option<u32>,
    /// A link being drawn from an output: its node and output.
    wire: Option<(u32, String)>,
    palette: Option<Palette>,
    dirty: bool,
    show_code: bool,
    status: Option<Status>,
    /// Why the last link wasn't made.
    refused: Option<String>,
    /// Frame the nodes when the canvas is next drawn (just opened).
    frame: bool,
    /// Files it wrote, with what they held before: for the editor's undo.
    pub written: Vec<(PathBuf, Option<String>)>,
}

/// A pin's colour, by its type.
fn type_color(ty: &str) -> Color32 {
    let t = ty.trim().trim_end_matches('?');
    match t {
        "number" => Color32::from_rgb(120, 200, 120),
        "string" => Color32::from_rgb(230, 120, 200),
        "boolean" => Color32::from_rgb(220, 90, 90),
        "vector" | "Color" => Color32::from_rgb(235, 200, 80),
        "Entity" => Color32::from_rgb(90, 150, 240),
        "any" | "" => Color32::from_rgb(160, 160, 170),
        _ if t.starts_with('{') => Color32::from_rgb(200, 150, 90),
        _ => Color32::from_rgb(90, 200, 200),
    }
}

/// A title bar's colour, by what the node is.
fn head_color(def: Option<&NodeDef>, t: &Tokens) -> Color32 {
    match def.map(|d| (&d.shape, d.exec)) {
        Some((DefShape::Event { .. } | DefShape::Builtin(Builtin::Function), _)) => {
            Color32::from_rgb(150, 50, 50)
        }
        Some((DefShape::Builtin(Builtin::CodeStatement | Builtin::CodeExpression), _)) => {
            Color32::from_rgb(90, 90, 100)
        }
        Some((
            DefShape::Builtin(
                Builtin::Branch
                | Builtin::Sequence
                | Builtin::For
                | Builtin::ForEach
                | Builtin::While
                | Builtin::Break
                | Builtin::Continue
                | Builtin::Return,
            ),
            _,
        )) => Color32::from_rgb(70, 70, 80),
        Some((_, true)) => Color32::from_rgb(50, 90, 150),
        Some((_, false)) => Color32::from_rgb(45, 110, 80),
        None => t.danger,
    }
}

/// A new visual script: a start and an update to fill in.
pub fn new_graph_text() -> String {
    let mut g = ScriptGraph::default();
    g.add("event:start", [0.0, 0.0]);
    g.add("event:update", [0.0, 140.0]);
    g.to_ron().unwrap_or_default()
}

/// Which settings a node has (beyond its inputs' values), by its kind.
fn settings_of(n: &Node) -> Vec<(&'static str, &'static str)> {
    let Some(def) = catalog().get(&n.kind) else {
        return Vec::new();
    };
    let mut v = Vec::new();
    match &def.shape {
        DefShape::Event { .. } => v.push(("params", "Parameter names")),
        DefShape::Builtin(b) => match b {
            Builtin::Function => {
                v.push(("name", "Name"));
                v.push(("params", "Parameters"));
            }
            Builtin::GetField | Builtin::SetField | Builtin::GetLocal | Builtin::SetLocal => {
                v.push(("name", "Name"));
                v.push(("type", "Type"));
            }
            Builtin::GetIn | Builtin::SetIn => v.push(("name", "Name")),
            Builtin::CallFunction | Builtin::CallAny | Builtin::CallMethod => {
                v.push(("name", "Name"));
                v.push(("count", "Arguments"));
            }
            Builtin::Return => v.push(("count", "Values")),
            Builtin::Sequence => v.push(("count", "Outputs")),
            Builtin::For => v.push(("var", "Variable")),
            Builtin::ForEach => {
                v.push(("key", "Key name"));
                v.push(("value", "Value name"));
            }
            _ => {}
        },
        _ => {}
    }
    if def.variadic {
        v.push(("count", "Extra inputs"));
    }
    v
}

impl ScriptGraphEditor {
    /// Opens the visual script in `path`.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.graph =
            ScriptGraph::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        self.path = Some(path.to_owned());
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.selected = None;
        self.wire = None;
        self.palette = None;
        self.status = None;
        self.refused = None;
        self.frame = true;
        self.open = true;
        Ok(())
    }

    /// The script's file, while one is open.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Reads the open script's file again (after an undo wrote it), keeping the view.
    pub fn reload(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.graph =
            ScriptGraph::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        self.selected = None;
        self.wire = None;
        self.status = None;
        Ok(())
    }

    /// Selects the node that made line `line` of the script's Luau (an error's), and shows
    /// it.
    pub fn show_line(&mut self, line: usize) {
        let name = self.name();
        let Ok(c) = self.graph.compile(&name) else {
            return;
        };
        if let Some(&id) = c.lines.get(line.wrapping_sub(1))
            && id != 0
        {
            self.selected = Some(id);
            if let Some(n) = self.graph.node(id) {
                self.pan = vec2(300.0 - n.pos[0], 200.0 - n.pos[1]);
            }
        }
    }

    fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or_else(|| "Script".to_owned(), |n| n.to_string_lossy().into_owned())
    }

    /// The window. Returns the script's path when it was saved (the project should look at it
    /// again), and an error for the console.
    pub fn ui(&mut self, ctx: &egui::Context) -> (Option<PathBuf>, Option<String>) {
        if !self.open {
            return (None, None);
        }
        let title = self.name();
        let mut open = true;
        let mut changed = false;
        egui::Window::new(format!("Visual Script · {title}"))
            .id(egui::Id::new("script-graph"))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .default_size(vec2(1200.0, 700.0))
            .collapsible(false)
            .show(ctx, |ui| {
                ui.set_min_size(vec2(820.0, 480.0));
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(270.0);
                        egui::ScrollArea::vertical()
                            .id_salt("script-graph-side")
                            .show(ui, |ui| changed |= self.side_ui(ui));
                    });
                    ui.separator();
                    changed |= self.canvas_ui(ui);
                });
            });
        crate::widgets::close_hover(ctx, egui::Id::new("script-graph"));
        if !open {
            self.open = false;
            self.palette = None;
        }
        if changed {
            self.dirty = true;
            self.status = None;
        }
        // Saved once the mouse is released (not on every step of a drag).
        let mut saved = None;
        let mut error = None;
        let typing = ctx.memory(|m| m.focused().is_some());
        if self.dirty && !ctx.input(|i| i.pointer.any_down()) && !typing {
            self.dirty = false;
            if let Some(path) = &self.path {
                match self.graph.to_ron() {
                    Ok(text) => {
                        self.written
                            .push((path.clone(), std::fs::read_to_string(path).ok()));
                        match std::fs::write(path, text) {
                            Ok(()) => saved = Some(path.clone()),
                            Err(e) => error = Some(format!("{}: {e}", path.display())),
                        }
                    }
                    Err(e) => error = Some(e),
                }
            }
        }
        (saved, error)
    }

    /// The graph compiled (once per change): its Luau, or what's wrong with it.
    fn status(&mut self) -> Status {
        if let Some(s) = &self.status {
            return s.clone();
        }
        let name = self.name();
        let s = match self.graph.compile(&name) {
            Ok(c) => {
                let mut errors = Vec::new();
                if let Err(e) = umbara_script::compile(c.code.as_bytes(), &name) {
                    // `…: 12: message`: the node that made line 12.
                    let line = e
                        .split(':')
                        .filter_map(|p| p.trim().parse::<usize>().ok())
                        .next();
                    let node = line
                        .and_then(|l| c.lines.get(l.wrapping_sub(1)))
                        .copied()
                        .unwrap_or(0);
                    let message = e.rsplit(": ").next().unwrap_or(&e).trim().to_owned();
                    errors.push((node, message));
                }
                Status {
                    code: c.code,
                    errors,
                }
            }
            Err(errs) => Status {
                code: String::new(),
                errors: errs.into_iter().map(|e| (e.node, e.message)).collect(),
            },
        };
        self.status = Some(s.clone());
        s
    }

    /// The script's fields, its code, whether it compiles, and the selected node.
    fn side_ui(&mut self, ui: &mut Ui) -> bool {
        let t = Tokens::get(ui.ctx());
        let mut changed = false;
        ui.label(RichText::new("Fields").font(theme::semibold(12.5)));
        ui.label(
            RichText::new("Shown in the Inspector, where each entity sets its own.")
                .size(11.0)
                .color(t.text_faint),
        );
        let mut remove = None;
        egui::Grid::new("script-graph-fields")
            .num_columns(4)
            .spacing(vec2(4.0, 3.0))
            .show(ui, |ui| {
                for (i, f) in self.graph.fields.iter_mut().enumerate() {
                    changed |= ui
                        .add(widgets::text_field(&mut f.name).desired_width(78.0))
                        .on_hover_text("Its name")
                        .changed();
                    changed |= ui
                        .add(widgets::text_field(&mut f.ty).desired_width(58.0))
                        .on_hover_text("Its type: number, string, boolean, vector, Entity…")
                        .changed();
                    changed |= ui
                        .add(
                            widgets::text_field(&mut f.default)
                                .desired_width(70.0)
                                .font(egui::FontId::monospace(11.0)),
                        )
                        .on_hover_text("Its default, as Luau writes it: 5, \"text\", Entity…")
                        .changed();
                    if ui.small_button("✕").on_hover_text("Remove it").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
        if let Some(i) = remove {
            self.graph.fields.remove(i);
            changed = true;
        }
        if ui.button("Add Field").clicked() {
            let mut k = self.graph.fields.len() + 1;
            while self
                .graph
                .fields
                .iter()
                .any(|f| f.name == format!("field{k}"))
            {
                k += 1;
            }
            self.graph.fields.push(Field {
                name: format!("field{k}"),
                ty: "number".to_owned(),
                default: "0".to_owned(),
            });
            changed = true;
        }
        ui.add_space(6.0);
        egui::CollapsingHeader::new("Code before and after")
            .id_salt("script-graph-code")
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Before the class (requires, helpers):")
                        .size(11.0)
                        .color(t.text_dim),
                );
                changed |= ui
                    .add(
                        egui::TextEdit::multiline(&mut self.graph.header)
                            .code_editor()
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .changed();
                ui.label(
                    RichText::new("After the fields (helpers that use the class):")
                        .size(11.0)
                        .color(t.text_dim),
                );
                changed |= ui
                    .add(
                        egui::TextEdit::multiline(&mut self.graph.after)
                            .code_editor()
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    )
                    .changed();
            });
        ui.add_space(6.0);
        let status = self.status();
        if status.errors.is_empty() {
            ui.label(RichText::new("Compiles").size(11.5).color(t.success));
        } else {
            for (node, message) in &status.errors {
                let title = self.graph.node(*node).map(Node::title);
                let text = match &title {
                    Some(tt) => format!("{tt}: {message}"),
                    None => message.clone(),
                };
                let r = ui.add(
                    egui::Label::new(RichText::new(text).size(11.5).color(t.danger))
                        .sense(Sense::click()),
                );
                if *node != 0 && r.on_hover_text("Show the node").clicked() {
                    self.selected = Some(*node);
                    if let Some(n) = self.graph.node(*node) {
                        self.pan = vec2(300.0 - n.pos[0], 200.0 - n.pos[1]);
                    }
                }
            }
        }
        if let Some(why) = &self.refused {
            ui.label(RichText::new(why).size(11.0).color(t.warning));
        }
        ui.checkbox(&mut self.show_code, "Show the Luau it makes");
        if self.show_code {
            egui::ScrollArea::both()
                .id_salt("script-graph-luau")
                .max_height(260.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&status.code)
                                .font(egui::FontId::monospace(10.5))
                                .color(t.text_dim),
                        )
                        .extend(),
                    );
                });
        }
        ui.add_space(8.0);
        ui.separator();
        changed |= self.node_ui(ui, &t);
        changed
    }

    /// The selected node: what it is, its settings and its note.
    fn node_ui(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let mut changed = false;
        let fields: Vec<String> = self.graph.fields.iter().map(|f| f.name.clone()).collect();
        let Some(id) = self.selected else {
            ui.label(
                RichText::new(
                    "Right-click the canvas (or press Space) to add a node; select one to set \
                     it up.",
                )
                .size(11.5)
                .color(t.text_faint),
            );
            return false;
        };
        let Some(n) = self.graph.node_mut(id) else {
            return false;
        };
        let def = catalog().get(&n.kind);
        ui.label(RichText::new(n.title()).font(theme::semibold(12.5)));
        if let Some(d) = def
            && !d.doc.is_empty()
        {
            ui.label(RichText::new(&d.doc).size(11.0).color(t.text_dim));
        }
        let settings = settings_of(n);
        let code = matches!(
            def.map(|d| &d.shape),
            Some(DefShape::Builtin(
                Builtin::CodeStatement | Builtin::CodeExpression
            ))
        );
        egui::Grid::new("script-graph-node")
            .num_columns(2)
            .show(ui, |ui| {
                for (key, label) in settings {
                    ui.label(label);
                    let mut v = n.value(key).unwrap_or("").to_owned();
                    let r = ui.add(widgets::text_field(&mut v).desired_width(150.0));
                    // A field's name: the script's fields to pick from.
                    if key == "name"
                        && matches!(n.kind.as_str(), "getfield" | "setfield")
                        && !fields.is_empty()
                    {
                        r.context_menu(|ui| {
                            for f in &fields {
                                if ui.button(f).clicked() {
                                    v = f.clone();
                                    ui.close();
                                }
                            }
                        });
                    }
                    if v != n.value(key).unwrap_or("") {
                        if v.is_empty() {
                            n.values.remove(key);
                        } else {
                            n.values.insert(key.to_owned(), v);
                        }
                        changed = true;
                    }
                    ui.end_row();
                }
            });
        if code {
            ui.label(RichText::new("Luau").size(11.0).color(t.text_dim));
            let mut text = n.value("text").unwrap_or("").to_owned();
            if ui
                .add(
                    egui::TextEdit::multiline(&mut text)
                        .code_editor()
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                )
                .changed()
            {
                n.values.insert("text".to_owned(), text);
                changed = true;
            }
        }
        ui.label(RichText::new("Note").size(11.0).color(t.text_dim));
        changed |= ui
            .add(
                egui::TextEdit::multiline(&mut n.comment)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            )
            .changed();
        changed
    }

    fn to_screen(&self, origin: Pos2, p: [f32; 2]) -> Pos2 {
        origin + (vec2(p[0], p[1]) + self.pan) * self.zoom
    }

    fn to_graph(&self, origin: Pos2, p: Pos2) -> Pos2 {
        ((p - origin) / self.zoom - self.pan).to_pos2()
    }

    /// Pans and zooms so every node is in `area`.
    fn frame_all(&mut self, area: Rect) {
        let mut min = vec2(f32::MAX, f32::MAX);
        let mut max = vec2(f32::MIN, f32::MIN);
        for n in &self.graph.nodes {
            let [w, h] = size(n);
            min = min.min(vec2(n.pos[0], n.pos[1] - note_height(n)));
            max = max.max(vec2(n.pos[0] + w, n.pos[1] + h));
        }
        if min.x > max.x {
            self.pan = vec2(40.0, 40.0);
            self.zoom = 1.0;
            return;
        }
        let span = (max - min) + vec2(80.0, 80.0);
        self.zoom = (area.width() / span.x)
            .min(area.height() / span.y)
            .clamp(0.25, 1.0);
        self.pan = -min + vec2(40.0, 40.0);
    }

    /// The canvas: links, nodes, and what the pointer does to them.
    fn canvas_ui(&mut self, ui: &mut Ui) -> bool {
        let t = Tokens::get(ui.ctx());
        let mut changed = false;
        if self.zoom <= 0.0 {
            self.zoom = 1.0;
        }
        let (area, bg) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        if self.frame {
            self.frame = false;
            self.frame_all(area);
        }
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, t.dock);
        let origin = area.min;
        let z = self.zoom;
        // A grid that moves with the canvas.
        let step = 24.0 * z;
        if step > 6.0 {
            let p = self.pan * z;
            let off = vec2(p.x.rem_euclid(step), p.y.rem_euclid(step));
            let line = Stroke::new(1.0, t.separator.gamma_multiply(0.4));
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
            self.pan += bg.drag_delta() / z;
        }
        if bg.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0
                && let Some(p) = ui.input(|i| i.pointer.hover_pos())
            {
                let before = self.to_graph(origin, p);
                self.zoom = (self.zoom * (1.0 + scroll * 0.0015)).clamp(0.2, 2.5);
                let after = self.to_graph(origin, p);
                self.pan += after - before;
            }
        }
        let z = self.zoom;
        if bg.clicked() {
            self.selected = None;
            self.palette = None;
        }
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let typing = ui.memory(|m| m.focused().is_some());
        if (bg.secondary_clicked()
            || (!typing
                && bg.hovered()
                && ui.input(|i| i.key_pressed(egui::Key::Space))
                && self.palette.is_none()))
            && let Some(p) = pointer.or_else(|| ui.input(|i| i.pointer.interact_pos()))
        {
            self.palette = Some(Palette {
                at: self.to_graph(origin, p),
                screen: p,
                filter: String::new(),
                from: None,
                focused: false,
            });
        }
        if !typing && bg.hovered() && ui.input(|i| i.key_pressed(egui::Key::F)) {
            self.frame_all(area);
        }
        let released = ui.input(|i| i.pointer.primary_released());
        let alt = ui.input(|i| i.modifiers.alt);
        let status = self.status();
        let wrong: Vec<u32> = status.errors.iter().map(|e| e.0).collect();
        // Where each node and pin is.
        struct Placed {
            id: u32,
            rect: Rect,
            /// (name, position, flow?, type)
            ins: Vec<(String, Pos2, bool, String)>,
            outs: Vec<(String, Pos2, bool, String)>,
        }
        let placed: Vec<Placed> = self
            .graph
            .nodes
            .iter()
            .map(|n| {
                let [w, h] = size(n);
                let rect = Rect::from_min_size(self.to_screen(origin, n.pos), vec2(w, h) * z);
                let mut ins = Vec::new();
                let mut outs = Vec::new();
                let row = |k: usize| rect.top() + (HEADER + ROW * (k as f32 + 0.5)) * z;
                if let Some(p) = n.pins() {
                    let mut k = 0;
                    if p.flow_in {
                        ins.push((
                            "in".to_owned(),
                            pos2(rect.left(), row(0)),
                            true,
                            String::new(),
                        ));
                        k = 1;
                    }
                    for (i, pin) in p.inputs.iter().enumerate() {
                        ins.push((
                            pin.name.clone(),
                            pos2(rect.left(), row(k + i)),
                            false,
                            pin.ty.clone(),
                        ));
                    }
                    for (i, f) in p.flows.iter().enumerate() {
                        outs.push((f.clone(), pos2(rect.right(), row(i)), true, String::new()));
                    }
                    for (i, pin) in p.outputs.iter().enumerate() {
                        outs.push((
                            pin.name.clone(),
                            pos2(rect.right(), row(p.flows.len() + i)),
                            false,
                            pin.ty.clone(),
                        ));
                    }
                }
                Placed {
                    id: n.id,
                    rect,
                    ins,
                    outs,
                }
            })
            .collect();
        let find = |id: u32| placed.iter().find(|p| p.id == id);
        let wire = |painter: &egui::Painter, a: Pos2, b: Pos2, color: Color32, width: f32| {
            let d = ((b.x - a.x).abs() * 0.5).max(40.0 * z);
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [a, a + vec2(d, 0.0), b - vec2(d, 0.0), b],
                false,
                Color32::TRANSPARENT,
                Stroke::new(width * z.max(0.6), color),
            ));
        };
        // Links, under the nodes.
        for l in &self.graph.links {
            let (Some(a), Some(b)) = (find(l.from), find(l.to)) else {
                continue;
            };
            let (Some(o), Some(i)) = (
                a.outs.iter().find(|o| o.0 == l.out),
                b.ins.iter().find(|i| i.0 == l.input),
            ) else {
                continue;
            };
            if o.2 {
                wire(&painter, o.1, i.1, Color32::from_gray(235), 2.6);
            } else {
                wire(
                    &painter,
                    o.1,
                    i.1,
                    type_color(&o.3).gamma_multiply(0.85),
                    2.0,
                );
            }
        }
        // Nodes.
        let mut drop_target: Option<(u32, String)> = None;
        let mut start_wire: Option<(u32, String)> = None;
        let mut unlink: Option<(u32, String)> = None;
        let mut cut: Option<(u32, String, bool)> = None;
        let mut moved: Option<(u32, Vec2)> = None;
        let mut select: Option<u32> = None;
        let mut values: Vec<(u32, String, String)> = Vec::new();
        let font = egui::FontId::proportional(11.5 * z);
        let mono = egui::FontId::monospace(10.5 * z);
        for (n, p) in self.graph.nodes.iter().zip(&placed) {
            let r = p.rect;
            let note = note_height(n) * z;
            if !r.expand2(vec2(0.0, note)).intersects(area) {
                continue;
            }
            let def = catalog().get(&n.kind);
            let selected = self.selected == Some(n.id);
            if !n.comment.is_empty() {
                painter.text(
                    r.left_top() - vec2(0.0, 2.0 * z),
                    egui::Align2::LEFT_BOTTOM,
                    &n.comment,
                    egui::FontId::proportional(11.0 * z),
                    t.text_faint,
                );
            }
            painter.rect_filled(r, 6.0 * z, t.card);
            let header = Rect::from_min_size(r.min, vec2(r.width(), HEADER * z));
            let round = (6.0 * z) as u8;
            painter.rect_filled(
                header,
                egui::CornerRadius {
                    nw: round,
                    ne: round,
                    sw: 0,
                    se: 0,
                },
                head_color(def, &t),
            );
            let outline = if wrong.contains(&n.id) {
                Stroke::new(2.0, t.danger)
            } else if selected {
                Stroke::new(2.0, t.accent)
            } else {
                Stroke::new(1.0, t.separator)
            };
            painter.rect_stroke(r, 6.0 * z, outline, egui::StrokeKind::Inside);
            painter.text(
                header.left_center() + vec2(8.0 * z, 0.0),
                egui::Align2::LEFT_CENTER,
                n.title(),
                egui::FontId::proportional(12.0 * z),
                Color32::WHITE,
            );
            let h = ui.interact(
                header,
                ui.id().with(("node", n.id)),
                Sense::click_and_drag(),
            );
            let title = n.title();
            h.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title.clone())
            });
            if h.dragged() {
                moved = Some((n.id, h.drag_delta() / z));
            }
            if h.clicked() || h.drag_started() {
                select = Some(n.id);
            }
            if let Some(d) = def
                && !d.doc.is_empty()
            {
                h.on_hover_text(&d.doc);
            }
            // Inputs: a pin, a label, and the value when nothing's linked.
            for (name, at, flow, ty) in &p.ins {
                let linked = self.graph.link_into(n.id, name).is_some();
                if *flow {
                    flow_pin(&painter, *at, z, linked);
                } else {
                    painter.circle(
                        *at,
                        PORT_R * z,
                        if linked { type_color(ty) } else { t.field },
                        Stroke::new(1.5, type_color(ty)),
                    );
                    painter.text(
                        *at + vec2(10.0 * z, 0.0),
                        egui::Align2::LEFT_CENTER,
                        name,
                        font.clone(),
                        t.text_dim,
                    );
                }
                let port = Rect::from_center_size(*at, Vec2::splat(PORT_R * 3.2 * z));
                let resp = ui.interact(
                    port,
                    ui.id().with(("in", n.id, name)),
                    Sense::click_and_drag(),
                );
                // Named for screen readers (and tests): "print ‹ in".
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!("{title} ‹ {name}"),
                    )
                });
                if resp.clicked() && alt {
                    cut = Some((n.id, name.clone(), true));
                }
                if resp.drag_started() && linked && !*flow {
                    unlink = Some((n.id, name.clone()));
                }
                if pointer.is_some_and(|p| port.contains(p)) {
                    drop_target = Some((n.id, name.clone()));
                }
                if !linked && !*flow && z > 0.55 {
                    let mut v = n.value(name).unwrap_or("").to_owned();
                    let label = name.chars().count() as f32 * CHAR + 16.0;
                    let width = (v.chars().count().max(3) as f32 * CHAR + 14.0).min(220.0);
                    let field = Rect::from_min_size(
                        pos2(at.x + label * z, at.y - 8.0 * z),
                        vec2(width * z, 16.0 * z),
                    );
                    let edit = egui::TextEdit::singleline(&mut v)
                        .font(egui::FontId::monospace(10.5 * z))
                        .margin(vec2(3.0, 0.0))
                        .hint_text(if ty.ends_with('?') || ty == "any" {
                            "nil"
                        } else {
                            ""
                        });
                    if ui.put(field, edit).changed() {
                        values.push((n.id, name.clone(), v));
                    }
                }
            }
            // Outputs: a pin and a label, right-aligned.
            for (name, at, flow, ty) in &p.outs {
                let linked = self
                    .graph
                    .links
                    .iter()
                    .any(|l| l.from == n.id && l.out == *name);
                if *flow {
                    flow_pin(&painter, *at, z, linked);
                    if name != "out" {
                        painter.text(
                            *at - vec2(10.0 * z, 0.0),
                            egui::Align2::RIGHT_CENTER,
                            name,
                            font.clone(),
                            t.text_dim,
                        );
                    }
                } else {
                    painter.circle(
                        *at,
                        PORT_R * z,
                        if linked { type_color(ty) } else { t.field },
                        Stroke::new(1.5, type_color(ty)),
                    );
                    painter.text(
                        *at - vec2(10.0 * z, 0.0),
                        egui::Align2::RIGHT_CENTER,
                        name,
                        font.clone(),
                        t.text_dim,
                    );
                }
                let port = Rect::from_center_size(*at, Vec2::splat(PORT_R * 3.2 * z));
                let resp = ui.interact(
                    port,
                    ui.id().with(("out", n.id, name)),
                    Sense::click_and_drag(),
                );
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!("{title} › {name}"),
                    )
                });
                if resp.clicked() && alt {
                    cut = Some((n.id, name.clone(), false));
                } else if resp.drag_started() {
                    start_wire = Some((n.id, name.clone()));
                }
                resp.on_hover_text(if *flow { "flow".to_owned() } else { ty.clone() });
            }
            // A code node's code.
            let lines = code_lines(n);
            if !lines.is_empty() {
                let rows = p.ins.len().max(p.outs.len()).max(1) as f32;
                let top = r.top() + (HEADER + ROW * rows) * z;
                for (i, l) in lines.iter().enumerate() {
                    painter.text(
                        pos2(r.left() + 10.0 * z, top + LINE * i as f32 * z),
                        egui::Align2::LEFT_TOP,
                        *l,
                        mono.clone(),
                        t.text,
                    );
                }
            }
        }
        if let Some((id, d)) = moved
            && let Some(n) = self.graph.node_mut(id)
        {
            n.pos[0] += d.x;
            n.pos[1] += d.y;
            changed = true;
        }
        if let Some(id) = select {
            self.selected = Some(id);
            self.palette = None;
        }
        for (id, input, v) in values {
            if let Some(n) = self.graph.node_mut(id) {
                if v.trim().is_empty() {
                    n.values.remove(&input);
                } else {
                    n.values.insert(input, v);
                }
                changed = true;
            }
        }
        if let Some((id, pin, input)) = cut {
            self.graph.links.retain(|l| {
                if input {
                    !(l.to == id && l.input == pin)
                } else {
                    !(l.from == id && l.out == pin)
                }
            });
            changed = true;
        }
        if let Some(w) = start_wire {
            self.wire = Some(w);
        }
        // Dragging a linked input away takes its link along.
        if let Some((to, input)) = unlink
            && let Some(l) = self.graph.link_into(to, &input).cloned()
        {
            self.graph.links.retain(|x| *x != l);
            self.wire = Some((l.from, l.out));
            changed = true;
        }
        if let Some((from, out)) = self.wire.clone() {
            let start = find(from).and_then(|p| p.outs.iter().find(|o| o.0 == out));
            if let (Some(o), Some(p)) = (start, pointer) {
                wire(&painter, o.1, p, t.text, 2.0);
            }
            if released {
                match drop_target {
                    Some((to, input)) => match self.graph.connect(from, &out, to, &input) {
                        Ok(()) => {
                            self.refused = None;
                            changed = true;
                        }
                        Err(e) => self.refused = Some(format!("Not linked: {e}")),
                    },
                    // Dropped on the canvas: a node to link it into.
                    None if pointer.is_some_and(|p| area.contains(p)) => {
                        if let Some(p) = pointer {
                            self.palette = Some(Palette {
                                at: self.to_graph(origin, p),
                                screen: p,
                                filter: String::new(),
                                from: Some((from, out)),
                                focused: false,
                            });
                        }
                    }
                    None => {}
                }
                self.wire = None;
            }
        }
        changed |= self.palette_ui(ui);
        // Delete removes the selected node.
        if let Some(id) = self.selected
            && !typing
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
        {
            self.graph.remove(id);
            self.selected = None;
            changed = true;
        }
        changed
    }

    /// The node search, when it's open: picking a node adds it (linked to the link it was
    /// opened from).
    fn palette_ui(&mut self, ui: &mut Ui) -> bool {
        let Some(pal) = &mut self.palette else {
            return false;
        };
        let t = Tokens::get(ui.ctx());
        // What the link it came from carries: a flow, or a value of a type.
        let from = pal.from.as_ref().and_then(|(id, out)| {
            let p = self.graph.node(*id)?.pins()?;
            if p.flows.contains(out) {
                Some(None)
            } else {
                p.outputs
                    .iter()
                    .find(|o| o.name == *out)
                    .map(|o| Some(o.ty.clone()))
            }
        });
        let words: Vec<String> = pal
            .filter
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        // The script's own fields and functions first, then the catalog.
        let mut entries: Vec<Entry> = Vec::new();
        for f in &self.graph.fields {
            entries.push((
                format!("Get self.{}", f.name),
                "getfield".to_owned(),
                "Fields".to_owned(),
                vec![
                    ("name".into(), f.name.clone()),
                    ("type".into(), f.ty.clone()),
                ],
            ));
            entries.push((
                format!("Set self.{}", f.name),
                "setfield".to_owned(),
                "Fields".to_owned(),
                vec![
                    ("name".into(), f.name.clone()),
                    ("type".into(), f.ty.clone()),
                ],
            ));
        }
        for n in &self.graph.nodes {
            if n.kind == "function"
                && let Some(name) = n.value("name")
            {
                entries.push((
                    format!("Call self:{name}"),
                    "callfunction".to_owned(),
                    "Functions".to_owned(),
                    vec![
                        ("name".into(), name.to_owned()),
                        (
                            "count".into(),
                            umbara_script::visual::param_list(n.value("params").unwrap_or(""))
                                .len()
                                .to_string(),
                        ),
                    ],
                ));
            }
        }
        for d in &catalog().defs {
            entries.push((
                d.title.clone(),
                d.key.clone(),
                d.category.clone(),
                Vec::new(),
            ));
        }
        let fits_from = |key: &str| -> bool {
            let Some(from) = &from else {
                return true;
            };
            let Some(d) = catalog().get(key) else {
                return false;
            };
            match from {
                None => d.exec,
                Some(ty) => d.inputs.iter().any(|i| fits(ty, &i.ty)) || d.variadic,
            }
        };
        let shown: Vec<_> = entries
            .into_iter()
            .filter(|(title, key, category, _)| {
                let hay = format!("{title} {key} {category}").to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str())) && fits_from(key)
            })
            .take(300)
            .collect();
        let mut chosen = None;
        let mut close = false;
        let at = pal.screen;
        egui::Area::new(egui::Id::new("script-graph-palette"))
            .fixed_pos(at)
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(280.0);
                    let r = widgets::search_field(ui, &mut pal.filter, "Search nodes", 270.0);
                    if !pal.focused {
                        r.request_focus();
                        pal.focused = true;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        chosen = shown.first().cloned();
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                    egui::ScrollArea::vertical()
                        .max_height(340.0)
                        .show(ui, |ui| {
                            let mut last = String::new();
                            for e in &shown {
                                if e.2 != last {
                                    ui.label(RichText::new(&e.2).size(10.5).color(t.text_faint));
                                    last = e.2.clone();
                                }
                                let doc = catalog()
                                    .get(&e.1)
                                    .map(|d| d.doc.clone())
                                    .unwrap_or_default();
                                let b = ui.selectable_label(false, &e.0);
                                let b = if doc.is_empty() {
                                    b
                                } else {
                                    b.on_hover_text(doc)
                                };
                                if b.clicked() {
                                    chosen = Some(e.clone());
                                }
                            }
                            if shown.is_empty() {
                                ui.label(RichText::new("No node like that").color(t.text_faint));
                            }
                        });
                });
            });
        if close {
            self.palette = None;
            return false;
        }
        let Some((_, key, _, preset)) = chosen else {
            return false;
        };
        let at = pal.at;
        let from_link = pal.from.clone();
        self.palette = None;
        let id = self.graph.add(&key, [at.x, at.y]);
        if let Some(n) = self.graph.node_mut(id) {
            for (k, v) in preset {
                if !v.is_empty() && v != "any" {
                    n.values.insert(k, v);
                }
            }
        }
        // Linked to the link it was opened from: into its flow, or its first input that fits.
        if let Some((from, out)) = from_link {
            let target = match from {
                _ if self
                    .graph
                    .node(from)
                    .and_then(Node::pins)
                    .is_some_and(|p| p.flows.contains(&out)) =>
                {
                    Some("in".to_owned())
                }
                _ => {
                    let ty = self
                        .graph
                        .node(from)
                        .and_then(Node::pins)
                        .and_then(|p| p.outputs.into_iter().find(|o| o.name == out))
                        .map(|o| o.ty)
                        .unwrap_or_default();
                    self.graph
                        .node(id)
                        .and_then(Node::pins)
                        .and_then(|p| p.inputs.into_iter().find(|i| fits(&ty, &i.ty)))
                        .map(|i| i.name)
                }
            };
            if let Some(input) = target
                && let Err(e) = self.graph.connect(from, &out, id, &input)
            {
                self.refused = Some(format!("Not linked: {e}"));
            }
        }
        self.selected = Some(id);
        true
    }
}

/// A flow pin: a triangle pointing the way the flow goes.
fn flow_pin(painter: &egui::Painter, at: Pos2, z: f32, filled: bool) {
    let s = PORT_R * 1.3 * z;
    let points = vec![
        at + vec2(-s * 0.8, -s),
        at + vec2(s, 0.0),
        at + vec2(-s * 0.8, s),
    ];
    painter.add(Shape::convex_polygon(
        points,
        if filled {
            Color32::from_gray(235)
        } else {
            Color32::TRANSPARENT
        },
        Stroke::new(1.5, Color32::from_gray(235)),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_visual_script_compiles() {
        let text = new_graph_text();
        let Ok(g) = ScriptGraph::from_ron(&text) else {
            unreachable!("{text}")
        };
        let Ok(c) = g.compile("NewVisualScript") else {
            unreachable!()
        };
        assert!(
            c.code.contains("function NewVisualScript:start()"),
            "{}",
            c.code
        );
        assert!(
            c.code.contains("function NewVisualScript:update(dt)"),
            "{}",
            c.code
        );
        assert!(umbara_script::compile(c.code.as_bytes(), "NewVisualScript").is_ok());
    }

    #[test]
    fn every_node_has_settings_it_can_be_given() {
        for d in &catalog().defs {
            let n = Node {
                kind: d.key.clone(),
                ..Node::default()
            };
            assert!(n.pins().is_some(), "{}", d.key);
            for (key, _) in settings_of(&n) {
                assert!(!key.is_empty());
            }
        }
    }
}
