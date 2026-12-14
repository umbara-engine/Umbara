//! The shader graph editor: a window with a canvas of nodes joined by links; at its left the
//! graph's settings and the selected node's; at its right (the toolbar's WGSL) the shader it
//! makes; at its bottom whether it compiles and the zoom.
//!
//! - Drag a node's title to move it; click to select it; Delete removes it.
//! - Drag from an output (right) to an input (left) to link them; drag a linked input away to
//!   unlink it. An input with no link shows its value, which can be dragged.
//! - Right-click the canvas (or press Space) to add a node: type to search, or browse its
//!   categories. Drag the empty canvas (or with the middle button) to pan; scroll to zoom; F
//!   frames the selected node, Home all of them. Shift+Space (or the toolbar's button, or a
//!   double-click on the title) fills the editor with the window.
//!
//! Changes are saved when the mouse is released, and the project reads the graph again: the
//! materials using it change at once.

use std::path::{Path, PathBuf};

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2};
use umbara_assets::SurfaceMode;
use umbara_assets::graph::{
    CATEGORIES, GraphNode, GraphStage, NodeKind, PropKind, ShaderGraph, TexDefault, node_doc,
};

use crate::graph_ui::{self, Mark, PickItem, Picked, Picker, Shell, ViewOp};
use crate::theme::{self, Tokens};
use crate::widgets;

const NODE_W: f32 = 160.0;
const HEADER_H: f32 = 22.0;
const ROW_H: f32 = 20.0;
const PORT_R: f32 = 5.0;
/// What names the window (and its panels).
const KEY: &str = "shader-graph";

#[derive(Default)]
pub struct GraphEditor {
    pub open: bool,
    path: Option<PathBuf>,
    graph: ShaderGraph,
    pan: Vec2,
    zoom: f32,
    selected: Option<u32>,
    /// A link being drawn from an output: its node and output.
    wire: Option<(u32, u8)>,
    picker: Option<Picker>,
    /// The nodes picked last, latest first (their titles).
    recent: Vec<String>,
    shell: Shell,
    /// Frame the nodes when the canvas is next drawn (just opened).
    frame: bool,
    dirty: bool,
    /// What compiling it said (refreshed on change).
    status: Option<Result<(), String>>,
    /// Files it wrote, with what they held before: for the editor's undo.
    pub written: Vec<(PathBuf, Option<String>)>,
}

impl GraphEditor {
    /// Opens the graph in `path`.
    pub fn open(&mut self, path: &Path) -> Result<(), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.graph =
            ShaderGraph::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        self.path = Some(path.to_owned());
        self.pan = Vec2::ZERO;
        self.zoom = 1.0;
        self.selected = None;
        self.wire = None;
        self.picker = None;
        self.status = None;
        self.frame = true;
        self.open = true;
        Ok(())
    }

    /// The graph's file, while one is open.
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

    /// Reads the open graph's file again (after an undo wrote it), keeping the view.
    pub fn reload(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        self.graph =
            ShaderGraph::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        self.selected = None;
        self.wire = None;
        self.status = None;
        Ok(())
    }

    /// Shift+Space over the window: it fills the editor, or goes back. Whether it was over it.
    pub fn toggle_maximized(&mut self, ctx: &egui::Context) -> bool {
        self.open && self.shell.toggle_under_pointer(ctx)
    }

    /// The window (`work`: what it fills maximized). Returns the graph's path when it was
    /// saved (the project should look at it again), and an error for the console.
    /// `preview` draws the material sphere the shader makes in the area it's given (see
    /// [`Self::previewed`]).
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        work: Rect,
        preview: &mut dyn FnMut(&mut Ui),
    ) -> (Option<PathBuf>, Option<String>) {
        if !self.open {
            return (None, None);
        }
        let title = self.path.as_ref().and_then(|p| p.file_stem()).map_or_else(
            || "Shader Graph".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        let mut open = true;
        let mut changed = false;
        let mut shell = std::mem::take(&mut self.shell);
        graph_ui::window(
            ctx,
            KEY,
            format!("Shader Graph · {title}"),
            &mut shell,
            work,
            &mut open,
            |ui, shell| {
                let mut op = graph_ui::toolbar(ui, KEY, shell, "WGSL");
                let status = self
                    .status
                    .get_or_insert_with(|| compile(&self.graph))
                    .clone();
                let problems: Vec<String> = status.clone().err().into_iter().collect();
                let count = self.graph.nodes.len();
                let mut info = vec![format!("{count} node{}", if count == 1 { "" } else { "s" })];
                if let Some(n) = self
                    .selected
                    .and_then(|id| self.graph.nodes.iter().find(|n| n.id == id))
                {
                    info.insert(0, format!("Selected: {}", n.kind.title()));
                }
                let hint = if self.wire.is_some() {
                    "Let go on an input to link it"
                } else {
                    crate::graph_ui::HINT
                };
                op = graph_ui::status_bar(ui, KEY, self.zoom, &info, |ui| {
                    graph_ui::compile_status(ui, &problems);
                    ui.add_space(10.0);
                    graph_ui::hint(ui, hint);
                })
                .or(op);
                if !shell.hide_side {
                    graph_ui::side_panel(ui, KEY, |ui| {
                        self.preview_ui(ui, preview);
                        changed |= self.side_ui(ui);
                    });
                }
                if shell.show_code {
                    let code = self.graph.to_shader().unwrap_or_else(|e| e);
                    graph_ui::code_panel(ui, KEY, "The shader it makes", &code, false);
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
        if self.dirty && !ctx.input(|i| i.pointer.any_down()) {
            self.dirty = false;
            if let Some(path) = &self.path {
                match self.graph.to_ron() {
                    Ok(text) => {
                        // What it held, for undo.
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

    /// What the preview shows: the graph's file and its surface, when it makes a surface
    /// shader (a post-processing one shows in the views).
    pub fn previewed(&self) -> Option<(&Path, SurfaceMode)> {
        let path = self.path.as_deref()?;
        (self.open && self.graph.stage == GraphStage::Surface).then_some((path, self.graph.surface))
    }

    /// The side panel's first section: a sphere with the shader, as it is saved.
    fn preview_ui(&mut self, ui: &mut Ui, preview: &mut dyn FnMut(&mut Ui)) {
        let t = Tokens::get(ui.ctx());
        graph_ui::section(ui, "graph-preview-section", "Preview", true, |ui| {
            if self.graph.stage != GraphStage::Surface {
                ui.label(
                    RichText::new("A post-processing graph shows in the Scene and Game views, on the volumes that use it.")
                        .size(11.5)
                        .color(t.text_faint),
                );
                return;
            }
            let side = ui.available_width().clamp(80.0, 240.0);
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), side), Sense::hover());
            let area = Rect::from_center_size(rect.center(), vec2(side, side));
            ui.painter().rect_filled(area, t.radius_sm, t.field);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
            child.set_clip_rect(area.intersect(ui.clip_rect()));
            preview(&mut child);
            let problem = self.status.as_ref().is_some_and(Result::is_err);
            ui.label(
                RichText::new(if problem {
                    "As last saved: the graph doesn't compile now"
                } else {
                    "Drag to turn it, scroll to zoom"
                })
                .size(11.0)
                .color(if problem { t.warning } else { t.text_faint }),
            );
            ui.add_space(4.0);
        });
    }

    /// The side panel: the graph's settings, and the selected node's.
    fn side_ui(&mut self, ui: &mut Ui) -> bool {
        let t = Tokens::get(ui.ctx());
        let mut changed = false;
        graph_ui::section(ui, "graph-settings-section", "Shader", true, |ui| {
            changed |= self.settings_ui(ui);
        });
        let title = self
            .selected
            .and_then(|id| self.graph.nodes.iter().find(|n| n.id == id))
            .map_or_else(
                || "Node".to_owned(),
                |n| format!("Node · {}", n.kind.title()),
            );
        egui::CollapsingHeader::new(RichText::new(title).font(theme::semibold(12.5)))
            .id_salt("graph-node-section")
            .default_open(true)
            .show(ui, |ui| {
                if let Some(id) = self.selected
                    && let Some(n) = self.graph.nodes.iter_mut().find(|n| n.id == id)
                {
                    let doc = node_doc(&menu_title(&n.kind));
                    if !doc.is_empty() {
                        ui.label(RichText::new(doc).size(11.0).color(t.text_dim));
                        ui.add_space(2.0);
                    }
                    changed |= node_settings_ui(ui, n);
                } else {
                    ui.label(
                        RichText::new(
                            "Select a node to set it up. Right-click the canvas (or press Space) to add one.",
                        )
                        .size(11.5)
                        .color(t.text_faint),
                    );
                }
                ui.add_space(6.0);
            });
        changed
    }

    /// The graph's own settings: its name, stage, surface.
    fn settings_ui(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let g = &mut self.graph;
        egui::Grid::new("graph-settings")
            .num_columns(2)
            .spacing(vec2(8.0, 6.0))
            .show(ui, |ui| {
                ui.label("Name");
                changed |= ui.add(widgets::text_field(&mut g.name)).changed();
                ui.end_row();
                ui.label("Stage");
                let before = g.stage;
                egui::ComboBox::from_id_salt("graph-stage")
                    .selected_text(match g.stage {
                        GraphStage::Surface => "Surface",
                        GraphStage::Post => "Post-processing",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut g.stage, GraphStage::Surface, "Surface");
                        ui.selectable_value(&mut g.stage, GraphStage::Post, "Post-processing");
                    });
                if g.stage != before {
                    // The output node follows the stage.
                    let out = match g.stage {
                        GraphStage::Surface => NodeKind::SurfaceOutput,
                        GraphStage::Post => NodeKind::PostOutput,
                    };
                    let old: Vec<u32> = g
                        .nodes
                        .iter()
                        .filter(|n| {
                            matches!(n.kind, NodeKind::SurfaceOutput | NodeKind::PostOutput)
                        })
                        .map(|n| n.id)
                        .collect();
                    for id in old {
                        g.links.retain(|l| l.to != id);
                        if let Some(n) = g.nodes.iter_mut().find(|n| n.id == id) {
                            n.kind = out.clone();
                        }
                    }
                    changed = true;
                }
                ui.end_row();
                if g.stage == GraphStage::Surface {
                    ui.label("Unlit");
                    changed |= widgets::checkbox(ui, &mut g.unlit, 20.0).changed();
                    ui.end_row();
                    ui.label("Surface");
                    egui::ComboBox::from_id_salt("graph-surface")
                        .selected_text(format!("{:?}", g.surface))
                        .show_ui(ui, |ui| {
                            for s in [
                                SurfaceMode::Opaque,
                                SurfaceMode::Cutout,
                                SurfaceMode::Transparent,
                                SurfaceMode::Fade,
                                SurfaceMode::Additive,
                            ] {
                                changed |= ui
                                    .selectable_value(&mut g.surface, s, format!("{s:?}"))
                                    .changed();
                            }
                        });
                    ui.end_row();
                    ui.label("Bounds").on_hover_text(
                        "Meters its Vertex Offset may move things: objects are culled by their \
                         bounds grown by it",
                    );
                    changed |= ui
                        .add(
                            egui::DragValue::new(&mut g.bounds)
                                .range(0.0..=100.0)
                                .speed(0.05)
                                .suffix(" m"),
                        )
                        .changed();
                    ui.end_row();
                }
            });
        changed
    }

    fn to_screen(&self, origin: Pos2, p: [f32; 2]) -> Pos2 {
        origin + (vec2(p[0], p[1]) + self.pan) * self.zoom
    }

    fn to_graph(&self, origin: Pos2, p: Pos2) -> Pos2 {
        ((p - origin) / self.zoom - self.pan).to_pos2()
    }

    fn node_rect(&self, origin: Pos2, n: &GraphNode) -> Rect {
        let rows = n.kind.inputs().len().max(n.kind.outputs().len()) as f32;
        Rect::from_min_size(
            self.to_screen(origin, n.pos),
            vec2(NODE_W, HEADER_H + rows * ROW_H + 6.0) * self.zoom,
        )
    }

    fn input_pos(&self, r: Rect, i: usize) -> Pos2 {
        pos2(
            r.left(),
            r.top() + (HEADER_H + ROW_H * (i as f32 + 0.5)) * self.zoom,
        )
    }

    fn output_pos(&self, r: Rect, i: usize) -> Pos2 {
        pos2(
            r.right(),
            r.top() + (HEADER_H + ROW_H * (i as f32 + 0.5)) * self.zoom,
        )
    }

    /// Where node `n` is (graph space).
    fn bounds_of(n: &GraphNode) -> Rect {
        let rows = n.kind.inputs().len().max(n.kind.outputs().len()) as f32;
        Rect::from_min_size(
            pos2(n.pos[0], n.pos[1]),
            vec2(NODE_W, HEADER_H + rows * ROW_H + 6.0),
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
            }
        }
    }

    /// The canvas: nodes, links, and what the pointer does to them.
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
                let before = self.to_graph(origin, p);
                self.zoom = (self.zoom * (1.0 + scroll * 0.0015))
                    .clamp(graph_ui::MIN_ZOOM, graph_ui::MAX_ZOOM);
                let after = self.to_graph(origin, p);
                self.pan += after - before;
            }
        }
        if bg.clicked() {
            self.selected = None;
            self.picker = None;
        }
        // The node picker: a right-click, or Space alone (Shift+Space maximizes the window).
        let space = ui.input(|i| i.key_pressed(egui::Key::Space) && i.modifiers.is_none());
        if (bg.secondary_clicked() || (!typing && bg.hovered() && space && self.picker.is_none()))
            && let Some(p) = ui.input(|i| i.pointer.hover_pos().or(i.pointer.interact_pos()))
        {
            self.picker = Some(Picker::new(self.to_graph(origin, p), p, None));
        }
        if let Some((kind, at)) = self.picker_ui(ui, area) {
            let id = self.graph.next_id();
            self.graph.nodes.push(GraphNode {
                id,
                kind,
                pos: [at.x, at.y],
                values: Default::default(),
            });
            self.selected = Some(id);
            changed = true;
        }
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let released = ui.input(|i| i.pointer.primary_released());
        // Links, under the nodes.
        let rects: Vec<(u32, Rect)> = self
            .graph
            .nodes
            .iter()
            .map(|n| (n.id, self.node_rect(origin, n)))
            .collect();
        let rect_of = |id: u32| rects.iter().find(|(i, _)| *i == id).map(|(_, r)| *r);
        let wire = |painter: &egui::Painter, a: Pos2, b: Pos2, color: Color32, zoom: f32| {
            let d = ((b.x - a.x).abs() * 0.5).max(40.0 * zoom);
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [a, a + vec2(d, 0.0), b - vec2(d, 0.0), b],
                false,
                Color32::TRANSPARENT,
                Stroke::new(2.0 * zoom.max(0.6), color),
            ));
        };
        for l in &self.graph.links {
            if let (Some(a), Some(b)) = (rect_of(l.from), rect_of(l.to)) {
                wire(
                    &painter,
                    self.output_pos(a, l.output as usize),
                    self.input_pos(b, l.input as usize),
                    t.accent.gamma_multiply(0.8),
                    self.zoom,
                );
            }
        }
        // Nodes.
        let mut drop_target: Option<(u32, u8)> = None;
        let mut start_wire: Option<(u32, u8)> = None;
        let mut unlink: Option<(u32, u8)> = None;
        // Alt-clicked pins: everything linked to them goes (a node, its pin, an input?).
        let mut cut: Option<(u32, u8, bool)> = None;
        let alt = ui.input(|i| i.modifiers.alt);
        let mut moved: Option<(u32, Vec2)> = None;
        let mut select: Option<u32> = None;
        let mut values: Vec<(u32, u8, f32)> = Vec::new();
        let font = egui::FontId::proportional(11.5 * self.zoom);
        for n in &self.graph.nodes {
            let Some(r) = rect_of(n.id) else { continue };
            if !r.intersects(area) {
                continue;
            }
            let selected = self.selected == Some(n.id);
            painter.rect_filled(r, 6.0 * self.zoom, t.card);
            let header = Rect::from_min_size(r.min, vec2(r.width(), HEADER_H * self.zoom));
            let head_color = match n.kind {
                NodeKind::SurfaceOutput | NodeKind::PostOutput => t.accent.gamma_multiply(0.6),
                NodeKind::Property { .. } => Color32::from_rgb(70, 110, 160),
                _ => t.section,
            };
            painter.rect_filled(
                header,
                egui::CornerRadius {
                    nw: (6.0 * self.zoom) as u8,
                    ne: (6.0 * self.zoom) as u8,
                    sw: 0,
                    se: 0,
                },
                head_color,
            );
            painter.rect_stroke(
                r,
                6.0 * self.zoom,
                Stroke::new(
                    if selected { 2.0 } else { 1.0 },
                    if selected { t.accent } else { t.separator },
                ),
                egui::StrokeKind::Inside,
            );
            painter.text(
                header.left_center() + vec2(8.0 * self.zoom, 0.0),
                egui::Align2::LEFT_CENTER,
                n.kind.title(),
                egui::FontId::proportional(12.0 * self.zoom),
                t.text,
            );
            let h = ui.interact(
                header,
                ui.id().with(("node", n.id)),
                Sense::click_and_drag(),
            );
            if h.dragged() {
                moved = Some((n.id, h.drag_delta() / self.zoom));
            }
            if h.clicked() || h.drag_started() {
                select = Some(n.id);
            }
            // Inputs: a port, a label, and the value when nothing's linked.
            for (i, (label, default)) in n.kind.inputs().iter().enumerate() {
                let p = self.input_pos(r, i);
                let linked = self.graph.link_into(n.id, i as u8).is_some();
                painter.circle(
                    p,
                    PORT_R * self.zoom,
                    if linked { t.accent } else { t.field },
                    Stroke::new(1.0, t.text_dim),
                );
                painter.text(
                    p + vec2(10.0 * self.zoom, 0.0),
                    egui::Align2::LEFT_CENTER,
                    *label,
                    font.clone(),
                    t.text_dim,
                );
                let port = Rect::from_center_size(p, Vec2::splat(PORT_R * 3.0 * self.zoom));
                let resp =
                    ui.interact(port, ui.id().with(("in", n.id, i)), Sense::click_and_drag());
                if resp.clicked() && alt {
                    cut = Some((n.id, i as u8, true));
                } else if resp.drag_started() && linked {
                    unlink = Some((n.id, i as u8));
                }
                if pointer.is_some_and(|p| port.contains(p)) {
                    drop_target = Some((n.id, i as u8));
                }
                let uv_like = matches!(
                    n.kind,
                    NodeKind::SceneColor
                        | NodeKind::SceneDepth
                        | NodeKind::Property {
                            kind: PropKind::Texture(_),
                            ..
                        }
                ) || matches!(n.kind, NodeKind::SurfaceOutput if i == 2);
                if !linked && !uv_like && self.zoom > 0.6 {
                    let mut v = n.values.get(&(i as u8)).copied().unwrap_or(*default);
                    // On the right, unless an output's label is there.
                    let x = if i < n.kind.outputs().len() {
                        r.left() + 66.0 * self.zoom
                    } else {
                        r.right() - 54.0 * self.zoom
                    };
                    let field = Rect::from_min_size(
                        pos2(x, p.y - 8.0 * self.zoom),
                        vec2(46.0 * self.zoom, 16.0 * self.zoom),
                    );
                    if ui
                        .put(
                            field,
                            egui::DragValue::new(&mut v).speed(0.01).max_decimals(3),
                        )
                        .changed()
                    {
                        values.push((n.id, i as u8, v));
                    }
                }
            }
            // Outputs: a port and a label, right-aligned.
            for (i, label) in n.kind.outputs().iter().enumerate() {
                let p = self.output_pos(r, i);
                painter.circle(
                    p,
                    PORT_R * self.zoom,
                    t.accent,
                    Stroke::new(1.0, t.text_dim),
                );
                painter.text(
                    p - vec2(10.0 * self.zoom, 0.0),
                    egui::Align2::RIGHT_CENTER,
                    *label,
                    font.clone(),
                    t.text_dim,
                );
                let port = Rect::from_center_size(p, Vec2::splat(PORT_R * 3.0 * self.zoom));
                let resp = ui.interact(
                    port,
                    ui.id().with(("out", n.id, i)),
                    Sense::click_and_drag(),
                );
                if resp.clicked() && alt {
                    cut = Some((n.id, i as u8, false));
                } else if resp.drag_started() {
                    start_wire = Some((n.id, i as u8));
                }
            }
        }
        if let Some((id, d)) = moved
            && let Some(n) = self.graph.nodes.iter_mut().find(|n| n.id == id)
        {
            n.pos[0] += d.x;
            n.pos[1] += d.y;
            changed = true;
        }
        if let Some(id) = select {
            self.selected = Some(id);
        }
        for (id, i, v) in values {
            if let Some(n) = self.graph.nodes.iter_mut().find(|n| n.id == id) {
                n.values.insert(i, v);
                changed = true;
            }
        }
        if let Some(w) = start_wire {
            self.wire = Some(w);
        }
        // Alt-click on a pin: its links go.
        if let Some((node, pin, input)) = cut {
            let before = self.graph.links.len();
            self.graph.links.retain(|l| {
                if input {
                    !(l.to == node && l.input == pin)
                } else {
                    !(l.from == node && l.output == pin)
                }
            });
            changed |= self.graph.links.len() != before;
        }
        // Dragging a linked input away takes its link along.
        if let Some((to, input)) = unlink
            && let Some(l) = self.graph.link_into(to, input).copied()
        {
            self.graph.links.retain(|x| *x != l);
            self.wire = Some((l.from, l.output));
            changed = true;
        }
        if let Some((from, output)) = self.wire {
            if let (Some(r), Some(p)) = (rect_of(from), pointer) {
                wire(
                    &painter,
                    self.output_pos(r, output as usize),
                    p,
                    t.text,
                    self.zoom,
                );
            }
            if released {
                if let Some((to, input)) = drop_target {
                    changed |= self.graph.connect(from, output, to, input);
                }
                self.wire = None;
            }
        }
        // Delete over the graph removes the selected node (the key is the whole window's:
        // deleting an entity in the Hierarchy took the node with it).
        if let Some(id) = self.selected
            && ui.input(|i| i.key_pressed(egui::Key::Delete))
            && ui.rect_contains_pointer(area)
            && !typing
        {
            self.graph.remove(id);
            self.selected = None;
            changed = true;
        }
        changed
    }

    /// The node picker, when it's open: the node picked, and where it goes.
    fn picker_ui(&mut self, ui: &Ui, area: Rect) -> Option<(NodeKind, Pos2)> {
        let picker = self.picker.as_mut()?;
        let items = pick_items();
        let picked = graph_ui::picker_ui(
            ui.ctx(),
            egui::Id::new("shader-graph-picker"),
            picker,
            &items,
            &self.recent,
            area,
        );
        let at = picker.at;
        match picked {
            Picked::Open => None,
            Picked::Closed => {
                self.picker = None;
                None
            }
            Picked::Item(i) => {
                self.picker = None;
                let title = &items.get(i)?.title;
                graph_ui::remember(&mut self.recent, title);
                Some((NodeKind::from_title(title)?, at))
            }
        }
    }
}

/// The nodes the picker offers: the menu's, by category.
fn pick_items() -> Vec<PickItem> {
    let mut v = Vec::new();
    for (category, titles) in CATEGORIES {
        let color = match *category {
            "Input" => Color32::from_rgb(90, 150, 240),
            "Value" => Color32::from_rgb(235, 200, 80),
            "Math" | "Vector" => Color32::from_rgb(120, 200, 120),
            "Logic" => Color32::from_rgb(220, 90, 90),
            "UV" | "Noise" => Color32::from_rgb(90, 200, 200),
            _ => Color32::from_rgb(160, 160, 170),
        };
        for title in *titles {
            let Some(kind) = NodeKind::from_title(title) else {
                continue;
            };
            let ins: Vec<&str> = kind.inputs().iter().map(|(n, _)| *n).collect();
            let outs = kind.outputs();
            let sig = match (ins.is_empty(), outs.is_empty()) {
                (true, true) => String::new(),
                (false, true) => format!("({})", ins.join(", ")),
                _ => format!("({}) → {}", ins.join(", "), outs.join(", ")),
            };
            v.push(PickItem {
                title: (*title).to_owned(),
                group: String::new(),
                category: (*category).to_owned(),
                keywords: String::new(),
                doc: node_doc(title).to_owned(),
                sig,
                mark: Mark::Value(color),
                kind: graph_ui::Kind::None,
            });
        }
    }
    v
}

/// The menu's title for a node of kind `kind` (a property is shown by its name).
fn menu_title(kind: &NodeKind) -> String {
    match kind {
        NodeKind::Property { kind, .. } => match kind {
            PropKind::Float => "Float Property",
            PropKind::Range(..) => "Range Property",
            PropKind::Color => "Color Property",
            PropKind::HdrColor => "HDR Color Property",
            PropKind::Vector => "Vector Property",
            PropKind::Texture(_) => "Texture Property",
        }
        .to_owned(),
        NodeKind::Compare(_) => "Compare".to_owned(),
        k => k.title(),
    }
}

/// Whether the shader the graph makes compiles, and why not.
fn compile(g: &ShaderGraph) -> Result<(), String> {
    let text = g.to_shader()?;
    let decl = umbara_assets::ShaderDecl::parse(&text).map_err(|e| e.to_string())?;
    umbara_render::custom::check(&decl).map_err(|e| e.message)
}

/// The selected node's own settings: a property's name, kind and default; a value's value.
fn node_settings_ui(ui: &mut Ui, n: &mut GraphNode) -> bool {
    let mut changed = false;
    let color = |ui: &mut Ui, c: &mut [f32; 4]| {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let mut s = Color32::from_rgba_unmultiplied(byte(c[0]), byte(c[1]), byte(c[2]), byte(c[3]));
        if crate::color_field::srgba(ui, &mut s, true) {
            *c = s.to_srgba_unmultiplied().map(|v| f32::from(v) / 255.0);
            return true;
        }
        false
    };
    let four = |ui: &mut Ui, v: &mut [f32; 4]| {
        let mut ch = false;
        ui.horizontal(|ui| {
            for x in v.iter_mut() {
                ch |= ui.add(egui::DragValue::new(x).speed(0.01)).changed();
            }
        });
        ch
    };
    match &mut n.kind {
        NodeKind::Number(x) => {
            changed |= ui.add(egui::DragValue::new(x).speed(0.01)).changed();
        }
        NodeKind::Color(c) => changed |= color(ui, c),
        NodeKind::Vector(v) => changed |= four(ui, v),
        NodeKind::Compare(op) => {
            egui::ComboBox::from_id_salt("compare-op")
                .selected_text(op.symbol())
                .show_ui(ui, |ui| {
                    for o in umbara_assets::graph::CompareOp::ALL {
                        changed |= ui
                            .selectable_value(op, o, format!("A {} B", o.symbol()))
                            .changed();
                    }
                });
        }
        NodeKind::Custom { code } => {
            ui.label(
                RichText::new(
                    "WGSL: an expression of a, b, c and d (each a vec4<f32>), or a body \
                     that returns one.",
                )
                .size(11.0)
                .weak(),
            );
            changed |= ui
                .add(
                    egui::TextEdit::multiline(code)
                        .code_editor()
                        .desired_rows(4)
                        .desired_width(280.0),
                )
                .changed();
        }
        NodeKind::Property { name, kind, value } => {
            egui::Grid::new("node-settings")
                .num_columns(2)
                .show(ui, |ui| {
                    ui.label("Name");
                    changed |= ui.add(widgets::text_field(name)).changed();
                    ui.end_row();
                    match kind {
                        PropKind::Float => {
                            ui.label("Default");
                            changed |= ui
                                .add(egui::DragValue::new(&mut value[0]).speed(0.01))
                                .changed();
                        }
                        PropKind::Range(lo, hi) => {
                            ui.label("Min");
                            changed |= ui.add(egui::DragValue::new(lo).speed(0.01)).changed();
                            ui.end_row();
                            ui.label("Max");
                            changed |= ui.add(egui::DragValue::new(hi).speed(0.01)).changed();
                            ui.end_row();
                            ui.label("Default");
                            changed |= widgets::slider_with(
                                ui,
                                &mut value[0],
                                *lo..=*hi,
                                widgets::SliderOpts {
                                    width: Some(200.0),
                                    ..Default::default()
                                },
                            )
                            .changed();
                        }
                        PropKind::Color | PropKind::HdrColor => {
                            ui.label("Default");
                            changed |= color(ui, value);
                        }
                        PropKind::Vector => {
                            ui.label("Default");
                            changed |= four(ui, value);
                        }
                        PropKind::Texture(d) => {
                            ui.label("Default");
                            egui::ComboBox::from_id_salt("tex-default")
                                .selected_text(format!("{d:?}"))
                                .show_ui(ui, |ui| {
                                    for x in [
                                        TexDefault::White,
                                        TexDefault::Black,
                                        TexDefault::Gray,
                                        TexDefault::Normal,
                                    ] {
                                        changed |=
                                            ui.selectable_value(d, x, format!("{x:?}")).changed();
                                    }
                                });
                        }
                    }
                    ui.end_row();
                });
            ui.label(
                RichText::new("Each material using the shader sets its own value.")
                    .size(11.0)
                    .weak(),
            );
        }
        _ => {
            ui.label(
                RichText::new("Nothing to set: link its inputs.")
                    .size(11.5)
                    .weak(),
            );
        }
    }
    changed
}

/// A new graph file's text: a lit surface with a colour property, or a post-processing graph.
pub fn new_graph_text() -> String {
    ShaderGraph::default().to_ron().unwrap_or_default()
}

pub fn new_post_graph_text() -> String {
    ShaderGraph::post().to_ron().unwrap_or_default()
}

/// A new graph that is Standard, to change from there.
pub fn new_standard_graph_text() -> String {
    ShaderGraph::standard().to_ron().unwrap_or_default()
}

/// A new graph that is Unlit, to change from there.
pub fn new_unlit_graph_text() -> String {
    ShaderGraph::unlit().to_ron().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_assets::graph::Link;

    /// Delete removes the selected node only with the pointer over the graph: the key is the
    /// whole window's, and deleting an entity in the Hierarchy took the node with it.
    #[test]
    fn delete_elsewhere_keeps_the_selected_node() {
        let Ok(graph) = ShaderGraph::from_ron(&new_graph_text()) else {
            unreachable!("the template reads");
        };
        let Some(node) = graph.nodes.iter().map(|n| n.id).find(|&id| id != 1) else {
            unreachable!("the template has nodes");
        };
        let mut g = GraphEditor {
            open: true,
            graph,
            zoom: 1.0,
            selected: Some(node),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx, crate::theme::UiFont::default());
        let work = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0));
        let mut frame = |g: &mut GraphEditor, at: Pos2, delete: bool| {
            let mut events = vec![egui::Event::PointerMoved(at)];
            if delete {
                events.push(egui::Event::Key {
                    key: egui::Key::Delete,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let _ = g.ui(ui.ctx(), work, &mut |_| {});
            });
            out.textures_delta.clear();
        };
        let has = |g: &GraphEditor| g.graph.nodes.iter().any(|n| n.id == node);
        let away = pos2(1500.0, 950.0);
        frame(&mut g, away, false);
        frame(&mut g, away, true);
        assert!(has(&g), "pressed elsewhere: kept");
        let canvas = g.shell.canvas;
        assert!(canvas.width() > 10.0, "drawn: {canvas:?}");
        frame(&mut g, canvas.center(), false);
        frame(&mut g, canvas.center(), true);
        assert!(!has(&g), "pressed over the graph: removed");
    }

    /// The new graphs compile, and so does one using many kinds of node.
    #[test]
    fn graphs_compile_into_shaders() {
        for text in [
            new_graph_text(),
            new_post_graph_text(),
            new_standard_graph_text(),
            new_unlit_graph_text(),
        ] {
            let Ok(g) = ShaderGraph::from_ron(&text) else {
                unreachable!("the template reads");
            };
            assert_eq!(compile(&g), Ok(()), "{text}");
        }
        let mut g = ShaderGraph::default();
        let mut id = 10;
        let mut add = |g: &mut ShaderGraph, title: &str| {
            id += 1;
            let Some(kind) = NodeKind::from_title(title) else {
                unreachable!("{title} is a node");
            };
            g.nodes.push(GraphNode {
                id,
                kind,
                pos: [0.0, 0.0],
                values: Default::default(),
            });
            id
        };
        let tex = add(&mut g, "Texture Property");
        let uv = add(&mut g, "UV");
        let time = add(&mut g, "Time");
        let sin = add(&mut g, "Sin");
        let lerp = add(&mut g, "Lerp");
        let fresnel = add(&mut g, "Fresnel");
        let split = add(&mut g, "Split");
        let combine = add(&mut g, "Combine");
        let smooth = add(&mut g, "Smoothstep");
        for (from, output, to, input) in [
            (uv, 0, tex, 0),
            (time, 0, sin, 0),
            (tex, 1, lerp, 0),
            (2, 0, lerp, 1),
            (sin, 0, lerp, 2),
            (lerp, 0, 1, 0),
            (fresnel, 0, smooth, 2),
            (smooth, 0, 1, 6),
            (uv, 0, split, 0),
            (split, 0, combine, 0),
            (split, 1, combine, 1),
            (combine, 0, 1, 4),
            (tex, 6, 1, 2),
        ] {
            assert!(g.connect(from, output, to, input), "{from} → {to}");
        }
        assert!(!g.links.contains(&Link {
            from: 1,
            output: 0,
            to: 1,
            input: 0
        }));
        assert_eq!(compile(&g), Ok(()), "{}", g.to_shader().unwrap_or_default());
    }
}
