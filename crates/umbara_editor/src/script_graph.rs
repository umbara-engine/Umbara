//! The visual script editor: a window with a canvas of nodes; at its left the script's fields,
//! the selected node's settings and the script's code before and after them; at its right
//! (the toolbar's Luau) the Luau it makes; at its bottom whether it compiles and the zoom.
//!
//! - White links are the flow (what runs next, from an event), coloured ones carry values.
//! - Drag from an output to an input to link them (a flow output to a node's flow input);
//!   drag a linked input away to unlink it; Alt-click a pin to unlink everything on it.
//! - Right-click the canvas, press Space, or drop a link on the empty canvas to add a node:
//!   type to search, or browse its categories (dropping a link offers only the nodes it can
//!   go into, and links it).
//! - Drag a field from the side panel onto the canvas to read it (with Alt, to set it).
//! - Drag a node's title to move it, click to select it; Delete removes it. F frames the
//!   selected node, Home all of them; + and − zoom, as the status bar's zoom does.
//! - Drag the empty canvas (or with the middle button) to pan; scroll to zoom. Shift+Space (or
//!   the toolbar's button, or a double-click on the title) fills the editor with the window.
//!
//! Changes are saved when the mouse is released; the script is compiled to Luau as the game
//! reads it, so a playing game takes the change at once.

use std::path::{Path, PathBuf};

use egui::{Color32, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use umbara_script::visual::catalog::{Builtin, NodeDef, Shape as DefShape, catalog};
use umbara_script::visual::layout::{CHAR, HEADER, LINE, ROW, code_lines, note_height, size};
use umbara_script::visual::{Field, Node, ScriptGraph, fits};

use crate::graph_ui::{self, Kind, Mark, PickItem, Picked, Picker, Shell, ViewOp};
use crate::theme::{self, Tokens};
use crate::widgets;

const PORT_R: f32 = 5.0;
/// What names the window (and its panels).
const KEY: &str = "script-graph";

/// Settings a node the picker offers starts with (a field's name and type).
type Preset = Vec<(String, String)>;

/// What compiling the graph said: its Luau, or what's wrong (by node; 0 for the graph).
#[derive(Clone)]
struct Status {
    code: String,
    errors: Vec<(u32, String)>,
}

/// A field of the script carried from the side panel to the canvas: its index.
#[derive(Clone, Copy, Debug)]
struct FieldDrag(usize);

/// The types a field is usually given (another can be typed).
const FIELD_TYPES: &[&str] = &[
    "number", "string", "boolean", "vector", "Entity", "Asset", "Curve",
];

/// A field's default when it's made of type `ty`, as Luau writes it.
fn default_for(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "number" => "0",
        "string" => "\"\"",
        "boolean" => "false",
        "vector" => "vector.create(0, 0, 0)",
        "Entity" => "Entity()",
        _ => return None,
    })
}

#[derive(Default)]
pub struct ScriptGraphEditor {
    pub open: bool,
    path: Option<PathBuf>,
    graph: ScriptGraph,
    pan: Vec2,
    zoom: f32,
    selected: Option<u32>,
    /// The field selected in the side panel (its settings show under the list).
    field: Option<usize>,
    /// A link being drawn from an output: its node and output.
    wire: Option<(u32, String)>,
    picker: Option<Picker>,
    /// The link the picker was opened from (dropped on the canvas): its node and output.
    pick_from: Option<(u32, String)>,
    /// The nodes picked last, latest first (their titles).
    recent: Vec<String>,
    shell: Shell,
    dirty: bool,
    status: Option<Status>,
    /// The problem the status bar showed last (a click shows the next).
    problem: usize,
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

/// The basic categories, in the order the picker lists them.
const BASICS: &[&str] = &[
    "Events",
    "Flow",
    "Logic",
    "Maths",
    "Values",
    "Variables",
    "Script",
    "Code",
];

/// Where the picker lists a catalog category: the basics, Luau's library (its lowercase
/// libraries and global functions) or the engine's API.
fn group_of(category: &str) -> &'static str {
    if BASICS.contains(&category) {
        "Basics"
    } else if category == "Functions" || category.starts_with(|c: char| c.is_lowercase()) {
        "Luau"
    } else {
        "Engine"
    }
}

/// A catalog node as the picker lists it.
fn pick_item(d: &NodeDef) -> PickItem {
    let pins = |pins: &[umbara_script::visual::catalog::Pin]| {
        pins.iter()
            .map(|p| {
                if p.ty.is_empty() {
                    p.name.clone()
                } else {
                    format!("{}: {}", p.name, p.ty)
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let sig = match (d.inputs.is_empty(), d.outputs.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("({})", pins(&d.inputs)),
        _ => format!("({}) → {}", pins(&d.inputs), pins(&d.outputs)),
    };
    PickItem {
        title: d.title.clone(),
        group: group_of(&d.category).to_owned(),
        category: d.category.clone(),
        keywords: d.key.clone(),
        doc: d.doc.clone(),
        sig,
        mark: match (&d.shape, d.exec) {
            (DefShape::Event { .. }, _) => Mark::Event,
            (_, true) => Mark::Flow,
            _ => Mark::Value(type_color(d.outputs.first().map_or("", |o| o.ty.as_str()))),
        },
        kind: kind_of(&d.shape),
    }
}

/// What a node of `shape` is, as the picker labels it.
fn kind_of(shape: &DefShape) -> Kind {
    match shape {
        DefShape::Event { .. } => Kind::Event,
        DefShape::Call { .. } => Kind::Function,
        DefShape::Method { .. } | DefShape::FieldCall { .. } => Kind::Method,
        DefShape::Get { .. } => Kind::Getter,
        DefShape::Set { .. } => Kind::Setter,
        DefShape::Builtin(b) => match b {
            Builtin::Branch
            | Builtin::Sequence
            | Builtin::For
            | Builtin::ForEach
            | Builtin::While
            | Builtin::Break
            | Builtin::Continue
            | Builtin::Return => Kind::Flow,
            Builtin::Function | Builtin::CallFunction | Builtin::CallAny => Kind::Function,
            Builtin::CallMethod => Kind::Method,
            Builtin::GetField
            | Builtin::GetLocal
            | Builtin::GetIn
            | Builtin::GetIndex
            | Builtin::SelfRef => Kind::Getter,
            Builtin::SetField | Builtin::SetLocal | Builtin::SetIn | Builtin::SetIndex => {
                Kind::Setter
            }
            Builtin::Number | Builtin::Str | Builtin::Bool | Builtin::Nil | Builtin::Vector => {
                Kind::Value
            }
            Builtin::Binary | Builtin::Unary | Builtin::Select => Kind::Operator,
            Builtin::CodeStatement | Builtin::CodeExpression => Kind::Code,
        },
    }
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
        self.field = None;
        self.wire = None;
        self.picker = None;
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
        self.field = self.field.filter(|&i| i < self.graph.fields.len());
        self.wire = None;
        self.status = None;
        Ok(())
    }

    /// Shift+Space over the window: it fills the editor, or goes back. Whether it was over it.
    pub fn toggle_maximized(&mut self, ctx: &egui::Context) -> bool {
        self.open && self.shell.toggle_under_pointer(ctx)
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
            self.show_node(id);
        }
    }

    /// Selects node `id` and pans to put it in the canvas's middle.
    fn show_node(&mut self, id: u32) {
        self.selected = Some(id);
        let Some(n) = self.graph.node(id) else {
            return;
        };
        let [w, h] = size(n);
        let middle = vec2(n.pos[0] + w / 2.0, n.pos[1] + h / 2.0);
        let canvas = self.shell.canvas;
        let half = if canvas.is_positive() {
            canvas.size() / 2.0
        } else {
            vec2(400.0, 250.0)
        };
        self.pan = half / self.zoom.max(0.01) - middle;
    }

    fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map_or_else(|| "Script".to_owned(), |n| n.to_string_lossy().into_owned())
    }

    /// The window (`work`: what it fills maximized). Returns the script's path when it was
    /// saved (the project should look at it again), and an error for the console.
    pub fn ui(&mut self, ctx: &egui::Context, work: Rect) -> (Option<PathBuf>, Option<String>) {
        if !self.open {
            return (None, None);
        }
        let title = self.name();
        let mut open = true;
        let mut changed = false;
        let mut shell = std::mem::take(&mut self.shell);
        graph_ui::window(
            ctx,
            KEY,
            format!("Visual Script · {title}"),
            &mut shell,
            work,
            &mut open,
            |ui, shell| {
                let mut op = graph_ui::toolbar(ui, KEY, shell, "Luau");
                let status = self.status();
                let problems: Vec<String> = status
                    .errors
                    .iter()
                    .map(|(node, message)| match self.graph.node(*node) {
                        Some(n) => format!("{}: {message}", n.title()),
                        None => message.clone(),
                    })
                    .collect();
                let count = self.graph.nodes.len();
                let mut info = vec![format!("{count} node{}", if count == 1 { "" } else { "s" })];
                if let Some(n) = self.selected.and_then(|id| self.graph.node(id)) {
                    info.insert(0, format!("Selected: {}", n.title()));
                }
                let mut show_problem = false;
                let hint = if self.wire.is_some() {
                    "Let go on an input to link it, or on the canvas to pick a node for it"
                } else {
                    crate::graph_ui::HINT
                };
                let refused = self.refused.clone();
                op = graph_ui::status_bar(ui, KEY, self.zoom, &info, |ui| {
                    show_problem = graph_ui::compile_status(ui, &problems);
                    let t = Tokens::get(ui.ctx());
                    ui.add_space(10.0);
                    match &refused {
                        Some(why) => {
                            ui.add(
                                egui::Label::new(RichText::new(why).size(11.5).color(t.warning))
                                    .truncate(),
                            );
                        }
                        None => graph_ui::hint(ui, hint),
                    }
                })
                .or(op);
                if show_problem {
                    let nodes: Vec<u32> = status
                        .errors
                        .iter()
                        .map(|e| e.0)
                        .filter(|&n| n != 0)
                        .collect();
                    if !nodes.is_empty() {
                        self.problem = (self.problem + 1) % nodes.len();
                        self.shell.canvas = shell.canvas;
                        self.show_node(nodes[self.problem]);
                    }
                }
                if !shell.hide_side {
                    graph_ui::side_panel(ui, KEY, |ui| changed |= self.side_ui(ui, &status));
                }
                if shell.show_code {
                    let code = if status.code.is_empty() {
                        "-- It doesn't compile: see the problems at the bottom."
                    } else {
                        status.code.as_str()
                    };
                    graph_ui::code_panel(ui, KEY, "The Luau it makes", code, true);
                }
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    changed |= self.canvas_ui(ui, shell, op);
                });
            },
        );
        self.shell = shell;
        if !open {
            self.open = false;
            self.picker = None;
            self.shell.closed();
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
                        match umbara_assets::write_atomic(path, text) {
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

    /// The side panel: the script's fields (a row each; the selected one's settings under
    /// them), the selected node, what's wrong, and the code before and after the class.
    fn side_ui(&mut self, ui: &mut Ui, status: &Status) -> bool {
        let t = Tokens::get(ui.ctx());
        let mut changed = false;
        graph_ui::section(ui, "script-graph-fields", "Fields", true, |ui| {
            changed |= self.fields_ui(ui, &t);
        });
        let title = self
            .selected
            .and_then(|id| self.graph.node(id))
            .map_or_else(|| "Node".to_owned(), |n| format!("Node · {}", n.title()));
        egui::CollapsingHeader::new(RichText::new(title).font(theme::semibold(12.5)))
            .id_salt("script-graph-node")
            .default_open(true)
            .show(ui, |ui| {
                changed |= self.node_ui(ui, &t);
                ui.add_space(6.0);
            });
        if !status.errors.is_empty() {
            graph_ui::section(ui, "script-graph-problems", "Problems", true, |ui| {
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
                        self.show_node(*node);
                    }
                }
            });
        }
        graph_ui::section(
            ui,
            "script-graph-code",
            "Code before and after",
            false,
            |ui| {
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
            },
        );
        changed
    }

    /// The fields: a row each (its type's colour, its name, its type), Add Field, and the
    /// selected one's name, type and default.
    fn fields_ui(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let mut changed = false;
        ui.label(
            RichText::new(
                "Shown in the Inspector, where each entity sets its own. Drag one onto the \
                 canvas to read it (with Alt, to set it).",
            )
            .size(11.0)
            .color(t.text_faint),
        );
        ui.add_space(2.0);
        for (i, f) in self.graph.fields.iter().enumerate() {
            let selected = self.field == Some(i);
            let resp = field_row(ui, f, selected, t);
            if resp.clicked() || resp.drag_started() {
                self.field = Some(i);
            }
            resp.dnd_set_drag_payload(FieldDrag(i));
            if resp.dragged() {
                // What's carried, beside the pointer.
                if let Some(p) = ui.ctx().pointer_hover_pos() {
                    let alt = ui.input(|i| i.modifiers.alt);
                    let text = format!("{} self.{}", if alt { "Set" } else { "Get" }, f.name);
                    let painter = ui.ctx().layer_painter(egui::LayerId::new(
                        egui::Order::Tooltip,
                        egui::Id::new("script-graph-field-drag"),
                    ));
                    let g = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), t.text);
                    let r = Rect::from_min_size(p + vec2(14.0, 8.0), g.size() + vec2(12.0, 6.0));
                    painter.rect_filled(r, t.radius, t.card);
                    painter.rect_stroke(
                        r,
                        t.radius,
                        Stroke::new(1.0, t.field_border),
                        egui::StrokeKind::Inside,
                    );
                    painter.galley(r.min + vec2(6.0, 3.0), g, t.text);
                }
            }
        }
        if self.graph.fields.is_empty() {
            ui.label(RichText::new("None yet.").size(11.5).color(t.text_faint));
        }
        ui.add_space(2.0);
        if widgets::icon_text_button(
            ui,
            "plus",
            "Add Field",
            "A field the Inspector shows, where each entity sets its own",
        )
        .clicked()
        {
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
            self.field = Some(self.graph.fields.len() - 1);
            changed = true;
        }
        // The selected field's settings.
        let Some(i) = self.field.filter(|&i| i < self.graph.fields.len()) else {
            return changed;
        };
        let mut remove = false;
        ui.add_space(4.0);
        egui::Frame::new()
            .fill(t.section)
            .corner_radius(t.radius)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let f = &mut self.graph.fields[i];
                // The fields as wide as the panel, beside their labels.
                let w = (ui.available_width() - 64.0).max(100.0);
                egui::Grid::new("script-graph-field")
                    .num_columns(2)
                    .spacing(vec2(8.0, 6.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new("Name").color(t.text_dim));
                        changed |= ui
                            .add(widgets::text_field(&mut f.name).desired_width(w))
                            .changed();
                        ui.end_row();
                        ui.label(RichText::new("Type").color(t.text_dim));
                        let before = f.ty.clone();
                        widgets::combo("script-graph-field-type")
                            .width(w)
                            .selected_text(&f.ty)
                            .show_ui(ui, |ui| {
                                for ty in FIELD_TYPES {
                                    if widgets::dropdown_item(ui, f.ty == *ty, ty).clicked() {
                                        f.ty = (*ty).to_owned();
                                    }
                                }
                                ui.separator();
                                ui.add(
                                    widgets::text_field(&mut f.ty)
                                        .hint_text("Another type")
                                        .desired_width(160.0),
                                );
                            })
                            .response
                            .on_hover_text("Its Luau type: what the pins reading it carry")
                            .widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::ComboBox,
                                    true,
                                    "Field type",
                                )
                            });
                        if f.ty != before {
                            // A value of the old type doesn't fit the new one: the new
                            // one's default instead (another type's default is kept, its
                            // own to write).
                            let known = default_for(&before).is_some();
                            if (known || f.default.trim().is_empty())
                                && let Some(d) = default_for(&f.ty)
                            {
                                f.default = d.to_owned();
                            }
                            changed = true;
                        }
                        ui.end_row();
                        ui.label(RichText::new("Default").color(t.text_dim));
                        changed |= ui
                            .add(
                                widgets::text_field(&mut f.default)
                                    .desired_width(w)
                                    .font(egui::FontId::monospace(11.0)),
                            )
                            .on_hover_text(
                                "As Luau writes it: 5, \"text\", Entity(), Color(1, 0, 0)",
                            )
                            .changed();
                        ui.end_row();
                    });
                ui.add_space(2.0);
                remove = widgets::icon_text_button(
                    ui,
                    "trash-2",
                    "Remove Field",
                    "Take the field away (the nodes reading it stay)",
                )
                .clicked();
            });
        if remove {
            self.graph.fields.remove(i);
            self.field = None;
            changed = true;
        }
        changed
    }

    /// The selected node: what it is, its settings and its note.
    fn node_ui(&mut self, ui: &mut Ui, t: &Tokens) -> bool {
        let mut changed = false;
        let fields: Vec<String> = self.graph.fields.iter().map(|f| f.name.clone()).collect();
        let Some(id) = self.selected else {
            ui.label(
                RichText::new(
                    "Select a node to set it up. Right-click the canvas (or press Space) to \
                     add one.",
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
        if let Some(d) = def
            && !d.doc.is_empty()
        {
            let width = ui.available_width();
            ui.label(graph_ui::doc_job(&d.doc, t.text_dim, t.text, width));
            ui.add_space(2.0);
        }
        let settings = settings_of(n);
        let code = matches!(
            def.map(|d| &d.shape),
            Some(DefShape::Builtin(
                Builtin::CodeStatement | Builtin::CodeExpression
            ))
        );
        let w = (ui.available_width() - 110.0).max(100.0);
        egui::Grid::new("script-graph-node")
            .num_columns(2)
            .spacing(vec2(8.0, 6.0))
            .show(ui, |ui| {
                for (key, label) in settings {
                    ui.label(RichText::new(label).color(t.text_dim));
                    let mut v = n.value(key).unwrap_or("").to_owned();
                    let r = ui.add(widgets::text_field(&mut v).desired_width(w));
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
                    .hint_text("Shown above the node")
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

    /// Where node `n` is (graph space), with its note above it.
    fn bounds_of(n: &Node) -> Rect {
        let [w, h] = size(n);
        Rect::from_min_max(
            pos2(n.pos[0], n.pos[1] - note_height(n)),
            pos2(n.pos[0] + w, n.pos[1] + h),
        )
    }

    /// Pans and zooms so the selected node (`only_selected`) or every node is in `area`;
    /// `opening`, readable (see [`graph_ui::opening`]).
    fn frame_nodes(&mut self, area: Rect, only_selected: bool, opening: bool) {
        let mut bounds = Rect::NOTHING;
        for n in &self.graph.nodes {
            if !only_selected || self.selected == Some(n.id) {
                bounds = bounds.union(Self::bounds_of(n));
            }
        }
        if !bounds.is_positive() {
            if only_selected {
                return self.frame_nodes(area, false, opening);
            }
            self.pan = vec2(40.0, 40.0);
            self.zoom = 1.0;
            return;
        }
        (self.pan, self.zoom) = if opening {
            graph_ui::opening(bounds, area)
        } else {
            graph_ui::framed(bounds, area)
        };
    }

    /// What the toolbar, the status bar or a key asked of the view.
    fn view(&mut self, op: ViewOp, area: Rect) {
        let middle = area.center();
        match op {
            ViewOp::Zoom(z) => {
                graph_ui::zoom_about(&mut self.pan, &mut self.zoom, z, area.min, middle);
            }
            ViewOp::ZoomIn | ViewOp::ZoomOut => {
                let z = graph_ui::stepped(self.zoom, op == ViewOp::ZoomIn);
                graph_ui::zoom_about(&mut self.pan, &mut self.zoom, z, area.min, middle);
            }
            ViewOp::FrameAll => self.frame_nodes(area, false, false),
            ViewOp::FrameSelected => self.frame_nodes(area, true, false),
            ViewOp::AddNode => {
                self.picker = Some(Picker::new(
                    self.to_graph(area.min, middle),
                    middle - vec2(280.0, 200.0),
                    None,
                ));
                self.pick_from = None;
            }
        }
    }

    /// The canvas: links, nodes, and what the pointer does to them.
    fn canvas_ui(&mut self, ui: &mut Ui, shell: &mut Shell, op: Option<ViewOp>) -> bool {
        let t = Tokens::get(ui.ctx());
        let mut changed = false;
        if self.zoom <= 0.0 {
            self.zoom = 1.0;
        }
        let (area, bg) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        shell.canvas = area;
        if self.frame {
            self.frame = false;
            self.frame_nodes(area, false, true);
        }
        let typing = ui.memory(|m| m.focused().is_some());
        let keys = if bg.hovered() && !typing {
            graph_ui::view_keys(ui)
        } else {
            None
        };
        if let Some(op) = op.or(keys) {
            self.view(op, area);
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
                self.zoom = (self.zoom * (1.0 + scroll * 0.0015))
                    .clamp(graph_ui::MIN_ZOOM, graph_ui::MAX_ZOOM);
                let after = self.to_graph(origin, p);
                self.pan += after - before;
            }
        }
        let z = self.zoom;
        if bg.clicked() {
            self.selected = None;
            self.picker = None;
        }
        let pointer = ui.input(|i| i.pointer.hover_pos());
        // Space alone (Shift+Space maximizes the window).
        let space = ui.input(|i| i.key_pressed(egui::Key::Space) && i.modifiers.is_none());
        if (bg.secondary_clicked() || (!typing && bg.hovered() && space && self.picker.is_none()))
            && let Some(p) = pointer.or_else(|| ui.input(|i| i.pointer.interact_pos()))
        {
            self.picker = Some(Picker::new(self.to_graph(origin, p), p, None));
            self.pick_from = None;
        }
        // A field dragged from the side panel: read where it's let go (with Alt, set).
        if let Some(drag) = widgets::dropped::<FieldDrag>(&bg)
            && let Some(p) = pointer
            && let Some(f) = self.graph.fields.get(drag.0).cloned()
        {
            let alt = ui.input(|i| i.modifiers.alt);
            let at = self.to_graph(origin, p);
            let kind = if alt { "setfield" } else { "getfield" };
            let id = self.graph.add(kind, [at.x, at.y]);
            if let Some(n) = self.graph.node_mut(id) {
                n.values.insert("name".to_owned(), f.name);
                if !f.ty.is_empty() && f.ty != "any" {
                    n.values.insert("type".to_owned(), f.ty);
                }
            }
            self.selected = Some(id);
            changed = true;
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
            // What's wrong with it, or what it does.
            let problem = status.errors.iter().find(|e| e.0 == n.id);
            match (problem, def.filter(|d| !d.doc.is_empty())) {
                (Some((_, p)), _) => {
                    h.on_hover_text(RichText::new(p).color(t.danger));
                }
                (None, Some(d)) => {
                    h.on_hover_ui(|ui| {
                        ui.label(graph_ui::doc_job(&d.doc, t.text_dim, t.text, 320.0));
                    });
                }
                (None, None) => {}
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
            self.picker = None;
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
                            let context = match self.carried(from, &out) {
                                Some(None) => format!("From {out}, a flow: what it can run next"),
                                Some(Some(ty)) => format!("From {out}, a value of type {ty}"),
                                None => format!("From {out}"),
                            };
                            self.picker =
                                Some(Picker::new(self.to_graph(origin, p), p, Some(context)));
                            self.pick_from = Some((from, out));
                        }
                    }
                    None => {}
                }
                self.wire = None;
            }
        }
        changed |= self.picker_ui(ui, area);
        // Delete over the graph removes the selected node (the key is the whole window's:
        // deleting an entity in the Hierarchy took the node with it).
        if let Some(id) = self.selected
            && !typing
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
            && ui.rect_contains_pointer(area)
        {
            self.graph.remove(id);
            self.selected = None;
            changed = true;
        }
        changed
    }

    /// What a link from node `from`'s `out` carries: a flow (`None`), or a value of a type.
    fn carried(&self, from: u32, out: &str) -> Option<Option<String>> {
        let p = self.graph.node(from)?.pins()?;
        if p.flows.iter().any(|f| f == out) {
            Some(None)
        } else {
            p.outputs
                .iter()
                .find(|o| o.name == out)
                .map(|o| Some(o.ty.clone()))
        }
    }

    /// The nodes the picker offers, and the kind and settings of each: the script's own
    /// fields and functions first, then the catalog's, its basics, Luau's library and the
    /// engine's API; only those a link carrying `fitting` can go into, if it's given.
    fn entries(&self, fitting: Option<&Option<String>>) -> (Vec<PickItem>, Vec<(String, Preset)>) {
        let mut items = Vec::new();
        let mut kinds = Vec::new();
        let base = |kind: &str| catalog().get(kind).map(pick_item).unwrap_or_default();
        for f in &self.graph.fields {
            let preset = vec![
                ("name".to_owned(), f.name.clone()),
                ("type".to_owned(), f.ty.clone()),
            ];
            let mut get = base("getfield");
            get.title = format!("Get self.{}", f.name);
            get.sig = format!("→ {}: {}", f.name, f.ty);
            get.mark = Mark::Value(type_color(&f.ty));
            let mut set = base("setfield");
            set.title = format!("Set self.{}", f.name);
            set.sig = format!("({}: {})", f.name, f.ty);
            for (mut item, kind) in [(get, "getfield"), (set, "setfield")] {
                item.group = "This Script".to_owned();
                item.category = "Fields".to_owned();
                items.push(item);
                kinds.push((kind.to_owned(), preset.clone()));
            }
        }
        for n in &self.graph.nodes {
            if n.kind == "function"
                && let Some(name) = n.value("name")
            {
                let params = umbara_script::visual::param_list(n.value("params").unwrap_or(""));
                let mut item = base("callfunction");
                item.title = format!("Call self:{name}");
                item.group = "This Script".to_owned();
                item.category = "Functions".to_owned();
                item.sig = format!(
                    "({})",
                    params
                        .iter()
                        .map(|(p, ty)| if ty.is_empty() {
                            p.clone()
                        } else {
                            format!("{p}: {ty}")
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                items.push(item);
                kinds.push((
                    "callfunction".to_owned(),
                    vec![
                        ("name".to_owned(), name.to_owned()),
                        ("count".to_owned(), params.len().to_string()),
                    ],
                ));
            }
        }
        // The basics in their order, then Luau's and the engine's categories by name.
        let mut defs: Vec<&NodeDef> = catalog().defs.iter().collect();
        let rank = |d: &NodeDef| {
            let group = match group_of(&d.category) {
                "Basics" => 0,
                "Luau" => 1,
                _ => 2,
            };
            let basic = BASICS
                .iter()
                .position(|b| *b == d.category)
                .unwrap_or(usize::MAX);
            (group, basic, d.category.to_lowercase())
        };
        defs.sort_by_key(|d| rank(d));
        for d in defs {
            items.push(pick_item(d));
            kinds.push((d.key.clone(), Vec::new()));
        }
        let Some(from) = fitting else {
            return (items, kinds);
        };
        let fits_from = |key: &str| -> bool {
            let Some(d) = catalog().get(key) else {
                return false;
            };
            match from {
                None => d.exec,
                Some(ty) => d.inputs.iter().any(|i| fits(ty, &i.ty)) || d.variadic,
            }
        };
        items
            .into_iter()
            .zip(kinds)
            .filter(|(_, (kind, _))| fits_from(kind))
            .unzip()
    }

    /// The node picker, when it's open: picking a node adds it (linked to the link it was
    /// opened from).
    fn picker_ui(&mut self, ui: &mut Ui, area: Rect) -> bool {
        let Some(only_fitting) = self.picker.as_ref().map(|p| p.only_fitting) else {
            return false;
        };
        let carried = self
            .pick_from
            .as_ref()
            .and_then(|(id, out)| self.carried(*id, out));
        let fitting = if only_fitting { carried.as_ref() } else { None };
        let (items, kinds) = self.entries(fitting);
        let Some(picker) = &mut self.picker else {
            return false;
        };
        let picked = graph_ui::picker_ui(
            ui.ctx(),
            egui::Id::new("script-graph-picker"),
            picker,
            &items,
            &self.recent,
            area,
        );
        let at = picker.at;
        let i = match picked {
            Picked::Open => return false,
            Picked::Closed => {
                self.picker = None;
                self.pick_from = None;
                return false;
            }
            Picked::Item(i) => i,
        };
        self.picker = None;
        let from_link = self.pick_from.take();
        let (Some(item), Some((key, preset))) = (items.get(i), kinds.get(i)) else {
            return false;
        };
        graph_ui::remember(&mut self.recent, &item.title);
        let id = self.graph.add(key, [at.x, at.y]);
        if let Some(n) = self.graph.node_mut(id) {
            for (k, v) in preset {
                if !v.is_empty() && v != "any" {
                    n.values.insert(k.clone(), v.clone());
                }
            }
        }
        // Linked to the link it was opened from: into its flow, or its first input that fits.
        if let Some((from, out)) = from_link {
            let target = match self.carried(from, &out) {
                Some(None) => Some("in".to_owned()),
                carried => {
                    let ty = carried.flatten().unwrap_or_default();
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

/// A field's row in the side panel: its type's colour, its name, and its type at the right;
/// clicked to select it, dragged onto the canvas to read it.
fn field_row(ui: &mut Ui, f: &Field, selected: bool, t: &Tokens) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
    let name = f.name.clone();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.clone()));
    if ui.is_rect_visible(rect) {
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if selected {
            p.rect_filled(rect, t.radius_sm, t.row_selected);
        } else if resp.hovered() {
            p.rect_filled(rect, t.radius_sm, t.hover);
        }
        p.circle_filled(rect.left_center() + vec2(10.0, 0.0), 4.0, type_color(&f.ty));
        let g = p.layout_no_wrap(f.ty.clone(), egui::FontId::proportional(11.0), t.text_faint);
        let right = rect.right() - 8.0 - g.size().x;
        p.galley(
            pos2(right, rect.center().y - g.size().y / 2.0),
            g,
            t.text_faint,
        );
        p.with_clip_rect(rect.with_max_x(right - 8.0)).text(
            rect.left_center() + vec2(22.0, 0.0),
            egui::Align2::LEFT_CENTER,
            if f.name.is_empty() {
                "(no name)"
            } else {
                &f.name
            },
            egui::FontId::proportional(12.5),
            if f.name.is_empty() {
                t.text_faint
            } else {
                t.text
            },
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::Grab)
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
    fn the_picker_says_what_each_node_is() {
        for (key, kind) in [
            ("event:update", Kind::Event),
            ("call:Physics.raycast", Kind::Function),
            ("call:print", Kind::Function),
            ("method:Transform.rotate", Kind::Method),
            ("get:Transform.position", Kind::Getter),
            ("set:Transform.position", Kind::Setter),
            ("get:self.transform", Kind::Getter),
            ("getfield", Kind::Getter),
            ("setfield", Kind::Setter),
            ("branch", Kind::Flow),
            ("op:add", Kind::Operator),
            ("number", Kind::Value),
            ("code", Kind::Code),
        ] {
            let Some(d) = catalog().get(key) else {
                unreachable!("{key}")
            };
            assert_eq!(pick_item(d).kind, kind, "{key}");
        }
        // Every node of the catalog is one of them.
        assert!(
            catalog()
                .defs
                .iter()
                .all(|d| pick_item(d).kind != Kind::None)
        );
    }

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
