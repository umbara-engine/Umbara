//! What the graph editors (the shader graph, the visual script) share around their canvas:
//!
//! - a window that can fill the editor ([`Shell::maximized`]: the toolbar's button, Shift+Space
//!   over it, or a double-click on its title), with a toolbar to hide its side panel and show
//!   the code it makes;
//! - a status bar: whether it compiles, a hint for what the pointer does, how many nodes, and
//!   the zoom, picked from steps or framing them all;
//! - the view's steps: zooming about a point, framing nodes, the keys for both;
//! - the node picker: a search ranked by how well titles match, or categories to browse, the
//!   nodes used last first, and a description of the one highlighted.

use egui::{Align, Color32, Id, Layout, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::icons;
use crate::theme::{self, Tokens};
use crate::widgets;

/// How far the canvas zooms out and in.
pub const MIN_ZOOM: f32 = 0.2;
pub const MAX_ZOOM: f32 = 2.5;
/// A zoom step (the status bar's − and +, and the keys): a fifth more or less.
const STEP: f32 = 1.2;
/// The zooms the status bar offers.
pub const PRESETS: &[f32] = &[0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
/// The toolbar's and the status bar's heights.
const TOOLBAR_H: f32 = 32.0;
const STATUS_H: f32 = 24.0;

/// How the window shows: filling the editor or not, its panels, where its canvas is.
pub struct Shell {
    /// Filling the editor's panels (all but the menus, the toolbar and the status bar).
    pub maximized: bool,
    /// The side panel (the graph's settings and the selected node's) hidden.
    pub hide_side: bool,
    /// The code the graph makes shown, at the right.
    pub show_code: bool,
    /// The canvas as it was last drawn (screen): for the zoom's steps and framing.
    pub canvas: Rect,
    /// The window's layer, while it shows.
    layer: Option<egui::LayerId>,
}

/// What the graph editors' status bars say of their gestures (the same in each).
pub const HINT: &str = "Space or right-click: add a node · Del: delete · F: frame · Drag a linked input away or Alt-click a pin: unlink";

/// What the toolbar, the status bar or a key asks of the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewOp {
    /// This zoom, about the canvas's middle.
    Zoom(f32),
    ZoomIn,
    ZoomOut,
    /// Every node in view.
    FrameAll,
    /// The selected node in view (every node when none is).
    FrameSelected,
    /// The node picker, in the canvas's middle.
    AddNode,
}

impl Default for Shell {
    fn default() -> Self {
        Shell {
            maximized: false,
            hide_side: false,
            show_code: false,
            canvas: Rect::NOTHING,
            layer: None,
        }
    }
}

impl Shell {
    /// Shift+Space: maximized (or back) when the pointer is over the window. Whether it was.
    pub fn toggle_under_pointer(&mut self, ctx: &egui::Context) -> bool {
        let Some(layer) = self.layer else {
            return false;
        };
        let over = ctx
            .pointer_hover_pos()
            .is_some_and(|p| ctx.layer_id_at(p) == Some(layer));
        if over {
            self.maximized = !self.maximized;
        }
        over
    }

    /// Forgets the window (it was closed).
    pub fn closed(&mut self) {
        self.layer = None;
    }
}

/// The window, its title `title`, `key` naming it; `work` is what it fills maximized.
pub fn window(
    ctx: &egui::Context,
    key: &str,
    title: String,
    shell: &mut Shell,
    work: Rect,
    open: &mut bool,
    add: impl FnOnce(&mut Ui, &mut Shell),
) {
    let base = Id::new(key);
    // Its own id maximized: the window's place and size are kept for when it's restored.
    let id = if shell.maximized {
        base.with("maximized")
    } else {
        base
    };
    let w = egui::Window::new(title)
        .id(id)
        .open(open)
        .collapsible(false);
    let w = if shell.maximized {
        w.fixed_rect(work).movable(false)
    } else {
        let size = vec2(1200.0, 720.0).min(work.size() - vec2(40.0, 40.0));
        w.pivot(egui::Align2::CENTER_CENTER)
            .default_pos(work.center())
            .default_size(size)
            .min_size(vec2(760.0, 460.0))
    };
    let shown = w.show(ctx, |ui| add(ui, shell));
    widgets::close_hover(ctx, id);
    let Some(shown) = shown else {
        shell.layer = None;
        return;
    };
    let r = shown.response.rect;
    shell.layer = Some(shown.response.layer_id);
    // A double-click on the title: maximized, or back.
    let style = ctx.global_style();
    let frame = egui::Frame::window(&style);
    let heading = ctx.fonts_mut(|f| f.row_height(&egui::TextStyle::Heading.resolve(&style)));
    let bar = Rect::from_min_size(
        r.min,
        vec2(
            r.width(),
            heading + f32::from(frame.inner_margin.top) + f32::from(frame.inner_margin.bottom),
        ),
    );
    let double = ctx.input(|i| {
        i.pointer
            .button_double_clicked(egui::PointerButton::Primary)
    });
    if double
        && let Some(p) = ctx.input(|i| i.pointer.interact_pos())
        && bar.contains(p)
        && ctx.layer_id_at(p) == Some(shown.response.layer_id)
    {
        shell.maximized = !shell.maximized;
    }
}

/// Labels a response for screen readers (and the tests) by what it does.
fn named(resp: egui::Response, name: &str) -> egui::Response {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    resp
}

/// The toolbar, across the window's top: the side panel's toggle, Add Node and Frame All on
/// the left; the code's toggle (`code`: "Luau", "WGSL") and Maximize on the right.
pub fn toolbar(ui: &mut Ui, key: &str, shell: &mut Shell, code: &str) -> Option<ViewOp> {
    let t = Tokens::get(ui.ctx());
    let mut op = None;
    egui::Panel::top(Id::new(key).with("toolbar"))
        .exact_size(TOOLBAR_H)
        .frame(
            egui::Frame::new()
                .fill(t.chrome)
                .inner_margin(egui::Margin::symmetric(6, 0)),
        )
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let tip = if shell.hide_side {
                    "Show the side panel"
                } else {
                    "Hide the side panel"
                };
                let side = widgets::tool_button(ui, "panel-left", tip, !shell.hide_side, false);
                if named(side, tip).clicked() {
                    shell.hide_side = !shell.hide_side;
                }
                ui.add_space(6.0);
                if widgets::icon_text_button(
                    ui,
                    "square-plus",
                    "Add Node",
                    "Search the nodes to add one (Space, or right-click the canvas)",
                )
                .clicked()
                {
                    op = Some(ViewOp::AddNode);
                }
                if widgets::icon_text_button(
                    ui,
                    "scan",
                    "Frame All",
                    "Every node in view (Home; F frames the selected one)",
                )
                .clicked()
                {
                    op = Some(ViewOp::FrameAll);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (icon, name) = if shell.maximized {
                        ("minimize-2", "Restore the window")
                    } else {
                        ("maximize-2", "Maximize the window")
                    };
                    let tip = format!("{name} (Shift+Space, or a double-click on its title)");
                    let max = widgets::tool_button(ui, icon, &tip, shell.maximized, false);
                    if named(max, name).clicked() {
                        shell.maximized = !shell.maximized;
                    }
                    ui.add_space(4.0);
                    let tip = format!("Show the {code} it makes, at the right");
                    let c = widgets::text_button(ui, code, &tip, shell.show_code);
                    if named(c, code).clicked() {
                        shell.show_code = !shell.show_code;
                    }
                });
            });
        });
    op
}

/// The status bar, across the window's bottom: `left` (whether it compiles, a hint), then at
/// the right `info` (how many nodes…) and the zoom.
pub fn status_bar(
    ui: &mut Ui,
    key: &str,
    zoom: f32,
    info: &[String],
    left: impl FnOnce(&mut Ui),
) -> Option<ViewOp> {
    let t = Tokens::get(ui.ctx());
    let mut op = None;
    egui::Panel::bottom(Id::new(key).with("status"))
        .exact_size(STATUS_H)
        .frame(egui::Frame::new().fill(t.status_bar))
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let plus = icons::small_button(ui, "plus", "Zoom in (+)");
                    if plus.clicked() {
                        op = Some(ViewOp::ZoomIn);
                    }
                    ui.spacing_mut().interact_size.y = 18.0;
                    let zoom_box = widgets::combo(Id::new(key).with("zoom"))
                        .width(64.0)
                        // Tall enough for every preset and both framings, without a scroll.
                        .height(320.0)
                        .selected_text(RichText::new(percent(zoom)).size(11.5))
                        .show_ui(ui, |ui| {
                            for &z in PRESETS {
                                let on = (z - zoom).abs() < 0.005;
                                if widgets::dropdown_item(ui, on, &percent(z)).clicked() {
                                    op = Some(ViewOp::Zoom(z));
                                }
                            }
                            ui.separator();
                            if widgets::dropdown_item(ui, false, "Frame All (Home)").clicked() {
                                op = Some(ViewOp::FrameAll);
                            }
                            if widgets::dropdown_item(ui, false, "Frame Selected (F)").clicked() {
                                op = Some(ViewOp::FrameSelected);
                            }
                        })
                        .response
                        .on_hover_text("The zoom (scroll over the canvas, or + and −)");
                    let name = format!("Zoom {}", percent(zoom));
                    zoom_box.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, name.clone())
                    });
                    let minus = icons::small_button(ui, "minus", "Zoom out (−)");
                    if minus.clicked() {
                        op = Some(ViewOp::ZoomOut);
                    }
                    ui.add_space(12.0);
                    ui.spacing_mut().item_spacing.x = 18.0;
                    for s in info.iter().rev() {
                        ui.label(RichText::new(s).size(11.5).color(t.text_dim));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        left(ui);
                    });
                });
            });
        });
    op
}

/// A zoom as the status bar writes it: `100%`.
pub fn percent(zoom: f32) -> String {
    format!("{:.0}%", zoom * 100.0)
}

/// Whether it compiles, for the status bar's left: a tick and "Compiles", or a warning sign
/// and how many problems with the first (clicked: the caller shows it).
pub fn compile_status(ui: &mut Ui, problems: &[String]) -> bool {
    let t = Tokens::get(ui.ctx());
    match problems {
        [] => {
            icons::inline(ui, "circle-check", 13.0, t.success);
            ui.label(RichText::new("Compiles").size(11.5).color(t.text_dim));
            false
        }
        [first, rest @ ..] => {
            icons::inline(ui, "triangle-alert", 13.0, t.danger);
            let text = if rest.is_empty() {
                first.clone()
            } else {
                format!("{} problems · {first}", rest.len() + 1)
            };
            ui.add(
                egui::Label::new(RichText::new(text).size(11.5).color(t.danger))
                    .truncate()
                    .sense(Sense::click()),
            )
            .on_hover_text("Show the node it's on (again: the next)")
            .clicked()
        }
    }
}

/// A hint for the status bar (what keys and the pointer do), faint.
pub fn hint(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(t.text_faint)).truncate());
}

/// The view's keys, over the canvas and not typing: + and − zoom, F frames the selected node,
/// Home all of them.
pub fn view_keys(ui: &Ui) -> Option<ViewOp> {
    ui.input(|i| {
        if i.modifiers.command || i.modifiers.alt {
            return None;
        }
        if i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals) {
            Some(ViewOp::ZoomIn)
        } else if i.key_pressed(egui::Key::Minus) {
            Some(ViewOp::ZoomOut)
        } else if i.key_pressed(egui::Key::Home) {
            Some(ViewOp::FrameAll)
        } else if i.key_pressed(egui::Key::F) && !i.modifiers.shift {
            Some(ViewOp::FrameSelected)
        } else {
            None
        }
    })
}

/// The next zoom step in or out from `zoom`.
pub fn stepped(zoom: f32, inward: bool) -> f32 {
    let z = if inward { zoom * STEP } else { zoom / STEP };
    // Onto 100% when it passes it, so the steps come back to it.
    let z = if (zoom < 1.0 && z > 1.0) || (zoom > 1.0 && z < 1.0) {
        1.0
    } else {
        z
    };
    z.clamp(MIN_ZOOM, MAX_ZOOM)
}

/// Zooms to `to`, keeping the graph's point under `at` (screen) where it is. The canvas maps a
/// graph point `p` to `origin + (p + pan) * zoom`.
pub fn zoom_about(pan: &mut Vec2, zoom: &mut f32, to: f32, origin: Pos2, at: Pos2) {
    let to = to.clamp(MIN_ZOOM, MAX_ZOOM);
    let before = (at - origin) / *zoom - *pan;
    *zoom = to;
    let after = (at - origin) / to - *pan;
    *pan += after - before;
}

/// The pan and zoom that show `bounds` (graph space) in the middle of `area`, no closer than
/// 100%.
pub fn framed(bounds: Rect, area: Rect) -> (Vec2, f32) {
    let span = bounds.size() + vec2(80.0, 80.0);
    let zoom = (area.width() / span.x)
        .min(area.height() / span.y)
        .clamp(MIN_ZOOM, 1.0);
    let pan = (area.center() - area.min) / zoom - bounds.center().to_vec2();
    (pan, zoom)
}

/// The view a graph opens with: every node in view, unless that's too small to read (a
/// long graph), then at half size from its top-left corner.
pub fn opening(bounds: Rect, area: Rect) -> (Vec2, f32) {
    const READABLE: f32 = 0.5;
    let (pan, zoom) = framed(bounds, area);
    if zoom >= READABLE {
        return (pan, zoom);
    }
    (vec2(40.0, 40.0) / READABLE - bounds.min.to_vec2(), READABLE)
}

/// The code the graph makes, in a panel at the window's right; `luau` colours it.
pub fn code_panel(ui: &mut Ui, key: &str, title: &str, code: &str, luau: bool) {
    let t = Tokens::get(ui.ctx());
    egui::Panel::right(Id::new(key).with("code"))
        .resizable(true)
        .default_size(360.0)
        .size_range(220.0..=900.0)
        .frame(
            egui::Frame::new()
                .fill(t.panel)
                .inner_margin(egui::Margin::same(8)),
        )
        .show(ui, |ui| {
            widgets::fill(ui);
            ui.label(RichText::new(title).font(theme::semibold(12.5)));
            ui.add_space(4.0);
            egui::ScrollArea::both()
                .id_salt(Id::new(key).with("code-scroll"))
                .auto_shrink(false)
                .show(ui, |ui| {
                    let font = egui::FontId::monospace(11.0);
                    let label = if luau {
                        egui::Label::new(crate::code_view::layout(code, font, t.text, t.dark()))
                    } else {
                        egui::Label::new(RichText::new(code).font(font).color(t.text_dim))
                    };
                    ui.add(label.extend());
                });
        });
}

/// The side panel, at the window's left (resizable), holding `add`.
pub fn side_panel(ui: &mut Ui, key: &str, add: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    egui::Panel::left(Id::new(key).with("side"))
        .resizable(true)
        .default_size(300.0)
        .size_range(230.0..=560.0)
        .frame(egui::Frame::new().fill(t.panel))
        .show(ui, |ui| {
            widgets::fill(ui);
            egui::ScrollArea::vertical()
                .id_salt(Id::new(key).with("side-scroll"))
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            add(ui);
                        });
                });
        });
}

/// A section of the side panel: a header that folds it, open at first if `open`.
pub fn section(ui: &mut Ui, id: &str, title: &str, open: bool, add: impl FnOnce(&mut Ui)) {
    egui::CollapsingHeader::new(RichText::new(title).font(theme::semibold(12.5)))
        .id_salt(id)
        .default_open(open)
        .show(ui, |ui| {
            ui.add_space(2.0);
            add(ui);
            ui.add_space(6.0);
        });
}

/// A node the picker offers.
#[derive(Clone, Debug, Default)]
pub struct PickItem {
    pub title: String,
    /// Where it's listed: a group of categories ("" for none) and its category.
    pub group: String,
    pub category: String,
    /// More it's found by (what the file calls it).
    pub keywords: String,
    pub doc: String,
    /// Its inputs and outputs, written out: `a, b → result`.
    pub sig: String,
    pub mark: Mark,
    /// What it is (a function, a getter, an event…), labelled by its title.
    pub kind: Kind,
}

/// What a node is, as the label by its title in the picker says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// Called by the engine: it starts a flow.
    Event,
    /// Called by its name (`Physics.raycast`, `print`), or a function of the script's own.
    Function,
    /// Called on something (`transform:rotate`).
    Method,
    /// Reads a value: a property, a field, a variable.
    Getter,
    /// Changes one.
    Setter,
    /// Works values out (`a + b`, `not a`).
    Operator,
    /// Leads the flow (a branch, a loop).
    Flow,
    /// A value typed in.
    Value,
    /// Luau as it's written.
    Code,
    #[default]
    None,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Event => "Event",
            Kind::Function => "Function",
            Kind::Method => "Method",
            Kind::Getter => "Getter",
            Kind::Setter => "Setter",
            Kind::Operator => "Operator",
            Kind::Flow => "Flow",
            Kind::Value => "Value",
            Kind::Code => "Code",
            Kind::None => "",
        }
    }

    fn color(self) -> Color32 {
        match self {
            Kind::Event => Color32::from_rgb(222, 96, 96),
            Kind::Function => Color32::from_rgb(98, 150, 236),
            Kind::Method => Color32::from_rgb(160, 122, 238),
            Kind::Getter => Color32::from_rgb(86, 182, 118),
            Kind::Setter => Color32::from_rgb(226, 150, 70),
            Kind::Operator => Color32::from_rgb(70, 180, 180),
            Kind::Flow => Color32::from_rgb(200, 200, 200),
            Kind::Value => Color32::from_rgb(214, 190, 80),
            Kind::Code | Kind::None => Color32::from_rgb(150, 150, 150),
        }
    }
}

/// How wide a kind's label is drawn (the longest's width, so they line up).
const KIND_W: f32 = 58.0;

/// Paints `kind`'s label with its right edge at `right`, centred on `y`; the left edge it took.
fn paint_kind(painter: &egui::Painter, right: f32, y: f32, kind: Kind) -> f32 {
    if kind == Kind::None {
        return right;
    }
    let rect = Rect::from_min_max(pos2(right - KIND_W, y - 8.0), pos2(right, y + 8.0));
    let c = kind.color();
    painter.rect_filled(rect, 8.0, c.gamma_multiply(0.18));
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        kind.label(),
        egui::FontId::proportional(10.0),
        c,
    );
    rect.left()
}

/// The mark before a node's title: what it is at a glance.
#[derive(Clone, Copy, Debug, Default)]
pub enum Mark {
    /// It runs in the flow.
    Flow,
    /// It starts a flow.
    Event,
    /// It makes a value of this colour's type.
    Value(Color32),
    #[default]
    None,
}

/// The category of the nodes used last.
const RECENT: &str = "Recent";
/// How many nodes a search lists at most.
const MAX_FOUND: usize = 200;

/// The node picker, while it's open.
pub struct Picker {
    /// Where the node goes (graph space).
    pub at: Pos2,
    /// Where it opened (screen).
    pub screen: Pos2,
    pub filter: String,
    /// A link dropped on the canvas: what it carries ("A number output").
    pub context: Option<String>,
    /// With `context`: only the nodes the link can go into.
    pub only_fitting: bool,
    focused: bool,
    /// The category browsed (its group and name), with nothing searched.
    browsing: Option<(String, String)>,
    /// The highlighted entry of what's listed.
    highlight: usize,
    /// Scroll to the highlighted entry (the arrow keys moved it).
    scroll: bool,
}

impl Picker {
    pub fn new(at: Pos2, screen: Pos2, context: Option<String>) -> Self {
        Picker {
            at,
            screen,
            filter: String::new(),
            context,
            only_fitting: true,
            focused: false,
            browsing: None,
            highlight: 0,
            scroll: false,
        }
    }
}

/// What the picker did this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Picked {
    Open,
    Closed,
    /// This item (of those it was given).
    Item(usize),
}

/// A category the picker lists: its group, its name, its items (indices).
struct Category {
    group: String,
    name: String,
    items: Vec<usize>,
}

/// The categories, in their groups' order (the nodes used last first).
fn categories(items: &[PickItem], recent: &[String]) -> Vec<Category> {
    let mut cats: Vec<Category> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        match cats
            .iter_mut()
            .find(|c| c.group == it.group && c.name == it.category)
        {
            Some(c) => c.items.push(i),
            None => cats.push(Category {
                group: it.group.clone(),
                name: it.category.clone(),
                items: vec![i],
            }),
        }
    }
    // A group's categories together, where the group first comes.
    let mut groups: Vec<&str> = Vec::new();
    for it in items {
        if !groups.contains(&it.group.as_str()) {
            groups.push(&it.group);
        }
    }
    let order = |g: &str| groups.iter().position(|x| *x == g).unwrap_or(usize::MAX);
    cats.sort_by_key(|c| order(&c.group));
    let used: Vec<usize> = recent
        .iter()
        .filter_map(|r| items.iter().position(|i| i.title == *r))
        .collect();
    if !used.is_empty() {
        cats.insert(
            0,
            Category {
                group: String::new(),
                name: RECENT.to_owned(),
                items: used,
            },
        );
    }
    cats
}

/// How well `item` matches the search's `words` (lower is better), or not at all: a title that
/// is the word, starts with it, has a word starting with it, has it; then what it's also
/// called, or its category.
fn score(item: &PickItem, words: &[String]) -> Option<u32> {
    let title = item.title.to_lowercase();
    let rest = format!("{} {} {}", item.keywords, item.category, item.kind.label()).to_lowercase();
    let mut s = 0;
    for w in words {
        let w = w.as_str();
        s += if title == w {
            0
        } else if title.starts_with(w) {
            1
        } else if title.match_indices(w).any(|(i, _)| {
            !title[..i]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        }) {
            2
        } else if title.contains(w) {
            4
        } else if rest.contains(w) {
            6
        } else {
            return None;
        };
    }
    Some(s)
}

/// The items matching the search, best first (then the shortest titles).
fn found(items: &[PickItem], filter: &str) -> Vec<usize> {
    let words: Vec<String> = filter
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut v: Vec<(u32, usize, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| score(it, &words).map(|s| (s, it.title.chars().count(), i)))
        .collect();
    v.sort();
    v.into_iter().take(MAX_FOUND).map(|(_, _, i)| i).collect()
}

/// Paints a node's mark centred on `at`.
fn paint_mark(painter: &egui::Painter, at: Pos2, mark: Mark, t: &Tokens) {
    match mark {
        Mark::Flow => {
            let s = 4.5;
            painter.add(egui::Shape::convex_polygon(
                vec![
                    at + vec2(-s * 0.8, -s),
                    at + vec2(s, 0.0),
                    at + vec2(-s * 0.8, s),
                ],
                t.text,
                Stroke::NONE,
            ));
        }
        Mark::Event => {
            painter.circle_filled(at, 4.5, Color32::from_rgb(200, 70, 70));
        }
        Mark::Value(c) => {
            painter.circle_filled(at, 4.0, c);
        }
        Mark::None => {}
    }
}

/// A node's description laid out `width` wide, what's in backticks (`` `self.entity` ``) in
/// the code font and colour `code`, the backticks left out.
pub fn doc_job(doc: &str, color: Color32, code: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (k, part) in doc.split('`').enumerate() {
        let (font, c) = if k % 2 == 1 {
            (egui::FontId::monospace(10.5), code)
        } else {
            (egui::FontId::proportional(11.5), color)
        };
        job.append(part, 0.0, egui::TextFormat::simple(font, c));
    }
    job.wrap.max_width = width;
    job
}

/// `area` scrolled back to its top when the picker opens (it remembers where it was the last
/// time, which may hide the category it opens on).
fn from_top(area: egui::ScrollArea, opening: bool) -> egui::ScrollArea {
    if opening {
        area.vertical_scroll_offset(0.0)
    } else {
        area
    }
}

/// A row of the picker's list: the mark, the title, its kind at the right and its category
/// before it (`category`).
fn item_row(ui: &mut Ui, item: &PickItem, highlighted: bool, category: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    let title = item.title.clone();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title.clone()));
    if ui.is_rect_visible(rect) {
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if highlighted {
            p.rect_filled(rect, t.radius_sm, t.row_selected);
        } else if resp.hovered() {
            p.rect_filled(rect, t.radius_sm, t.hover);
        }
        paint_mark(&p, rect.left_center() + vec2(11.0, 0.0), item.mark, &t);
        // The kind at the far right, so the labels line up; then the category.
        let mut right = paint_kind(&p, rect.right() - 6.0, rect.center().y, item.kind) - 8.0;
        if category {
            let g = p.layout_no_wrap(
                item.category.clone(),
                egui::FontId::proportional(11.0),
                t.text_faint,
            );
            right -= g.size().x;
            p.galley(
                pos2(right, rect.center().y - g.size().y / 2.0),
                g,
                t.text_faint,
            );
            right -= 10.0;
        }
        p.with_clip_rect(Rect::from_x_y_ranges(rect.left()..=right, rect.y_range()))
            .text(
                rect.left_center() + vec2(24.0, 0.0),
                egui::Align2::LEFT_CENTER,
                &item.title,
                egui::FontId::proportional(12.5),
                t.text,
            );
    }
    resp
}

/// A category's row: its name, and how many nodes it has at the right.
fn category_row(ui: &mut Ui, name: &str, count: usize, selected: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    let label = name.to_owned();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.clone()));
    if ui.is_rect_visible(rect) {
        let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if selected {
            p.rect_filled(rect, t.radius_sm, t.row_selected);
        } else if resp.hovered() {
            p.rect_filled(rect, t.radius_sm, t.hover);
        }
        p.text(
            rect.right_center() - vec2(8.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            count.to_string(),
            egui::FontId::proportional(10.5),
            t.text_faint,
        );
        p.with_clip_rect(rect.with_max_x(rect.right() - 30.0)).text(
            rect.left_center() + vec2(8.0, 0.0),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(12.5),
            if selected { t.text } else { t.text_dim },
        );
    }
    resp
}

/// The picker, at the point it opened (kept inside `bounds`): a search field (typed into at
/// once); with nothing typed, the categories at the left and a category's nodes at the right;
/// typed, the nodes matching it, best first. The arrows move the highlight, Enter picks it,
/// Escape (or a click elsewhere) closes it. `recent`: the titles picked last, latest first.
pub fn picker_ui(
    ctx: &egui::Context,
    id: Id,
    p: &mut Picker,
    items: &[PickItem],
    recent: &[String],
    bounds: Rect,
) -> Picked {
    let t = Tokens::get(ctx);
    // Its first frame: the click that opened it may be pressed and let go in this one frame.
    let opening = !p.focused;
    let size = vec2(560.0, 430.0);
    let pos = pos2(
        p.screen.x.min(bounds.right() - size.x).max(bounds.left()),
        p.screen.y.min(bounds.bottom() - size.y).max(bounds.top()),
    );
    let searching = !p.filter.trim().is_empty();
    let cats = categories(items, recent);
    if !p
        .browsing
        .as_ref()
        .is_some_and(|(g, n)| cats.iter().any(|c| c.group == *g && c.name == *n))
    {
        p.browsing = cats.first().map(|c| (c.group.clone(), c.name.clone()));
    }
    let listed: Vec<usize> = if searching {
        found(items, &p.filter)
    } else {
        cats.iter()
            .find(|c| p.browsing.as_ref() == Some(&(c.group.clone(), c.name.clone())))
            .map(|c| c.items.clone())
            .unwrap_or_default()
    };
    let (up, down, enter, escape) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
        )
    });
    if down && p.highlight + 1 < listed.len() {
        p.highlight += 1;
        p.scroll = true;
    }
    if up && p.highlight > 0 {
        p.highlight -= 1;
        p.scroll = true;
    }
    p.highlight = p.highlight.min(listed.len().saturating_sub(1));
    let mut picked = if enter {
        listed.get(p.highlight).copied()
    } else {
        None
    };
    let body = 270.0;
    let shown = egui::Area::new(id)
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(size.x - 16.0);
                    let r = widgets::search_field(ui, &mut p.filter, "Search nodes", f32::INFINITY);
                    // Typing always searches: a click on a category or a node takes the focus
                    // away, so it's given back when nothing else has it.
                    if !p.focused || ui.ctx().memory(|m| m.focused().is_none()) {
                        r.request_focus();
                        p.focused = true;
                    }
                    if r.changed() {
                        p.highlight = 0;
                        p.scroll = true;
                    }
                    if let Some(c) = &p.context {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(c).size(11.0).color(t.text_dim));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let before = p.only_fitting;
                                ui.checkbox(&mut p.only_fitting, "Only what it can go into");
                                if p.only_fitting != before {
                                    p.highlight = 0;
                                }
                            });
                        });
                    }
                    ui.add_space(4.0);
                    let list = |ui: &mut Ui, p: &mut Picker, category: bool| {
                        let mut clicked = None;
                        from_top(
                            egui::ScrollArea::vertical()
                                .id_salt("picker-list")
                                .max_height(body)
                                .auto_shrink(false),
                            opening,
                        )
                        .show(ui, |ui| {
                            let moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
                            for (k, &i) in listed.iter().enumerate() {
                                let resp = item_row(ui, &items[i], k == p.highlight, category);
                                if resp.hovered() && moved {
                                    p.highlight = k;
                                }
                                if k == p.highlight && p.scroll {
                                    resp.scroll_to_me(None);
                                }
                                if resp.clicked() {
                                    clicked = Some(i);
                                }
                            }
                            if listed.is_empty() {
                                ui.label(RichText::new("No node like that").color(t.text_faint));
                            }
                        });
                        p.scroll = false;
                        clicked
                    };
                    if searching {
                        picked = picked.or(list(ui, p, true));
                    } else {
                        ui.horizontal_top(|ui| {
                            ui.allocate_ui_with_layout(
                                vec2(170.0, body),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_min_size(vec2(170.0, body));
                                    from_top(
                                        egui::ScrollArea::vertical()
                                            .id_salt("picker-categories")
                                            .max_height(body)
                                            .auto_shrink(false),
                                        opening,
                                    )
                                    .show(ui, |ui| {
                                        let mut group: Option<&str> = None;
                                        for c in &cats {
                                            if group != Some(c.group.as_str()) {
                                                group = Some(&c.group);
                                                if !c.group.is_empty() {
                                                    ui.add_space(4.0);
                                                    ui.label(
                                                        RichText::new(c.group.to_uppercase())
                                                            .size(10.0)
                                                            .color(t.text_faint),
                                                    );
                                                }
                                            }
                                            let on = p.browsing.as_ref()
                                                == Some(&(c.group.clone(), c.name.clone()));
                                            if category_row(ui, &c.name, c.items.len(), on)
                                                .clicked()
                                            {
                                                p.browsing =
                                                    Some((c.group.clone(), c.name.clone()));
                                                p.highlight = 0;
                                            }
                                        }
                                    });
                                },
                            );
                            // A line between them as tall as the lists (a separator
                            // would take the popup's height, and grow it every frame).
                            let (line, _) = ui.allocate_exact_size(vec2(9.0, body), Sense::hover());
                            ui.painter().vline(
                                line.center().x,
                                line.y_range(),
                                Stroke::new(1.0, t.separator),
                            );
                            ui.vertical(|ui| {
                                picked = picked.or(list(ui, p, false));
                            });
                        });
                    }
                    ui.separator();
                    // What's highlighted: its title, category, pins and what it does.
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
                    let painter = ui.painter().with_clip_rect(rect);
                    if let Some(item) = listed.get(p.highlight).map(|&i| &items[i]) {
                        paint_mark(&painter, rect.left_top() + vec2(6.0, 9.0), item.mark, &t);
                        let g = painter.layout_no_wrap(
                            item.title.clone(),
                            theme::semibold(12.5),
                            t.text,
                        );
                        let mut w = g.size().x;
                        painter.galley(rect.left_top() + vec2(16.0, 1.0), g, t.text);
                        if item.kind != Kind::None {
                            let left = rect.left() + 24.0 + w;
                            paint_kind(&painter, left + KIND_W, rect.top() + 9.0, item.kind);
                            w += KIND_W + 8.0;
                        }
                        painter.text(
                            rect.left_top() + vec2(24.0 + w, 3.0),
                            egui::Align2::LEFT_TOP,
                            &item.category,
                            egui::FontId::proportional(11.0),
                            t.text_faint,
                        );
                        let mut y = 20.0;
                        if !item.sig.is_empty() {
                            painter.text(
                                rect.left_top() + vec2(16.0, y),
                                egui::Align2::LEFT_TOP,
                                &item.sig,
                                egui::FontId::monospace(10.5),
                                t.text_faint,
                            );
                            y += 15.0;
                        }
                        let doc = if item.doc.is_empty() {
                            "No description."
                        } else {
                            &item.doc
                        };
                        let job = doc_job(doc, t.text_dim, t.text, rect.width() - 20.0);
                        let g = painter.layout_job(job);
                        painter.galley(rect.left_top() + vec2(16.0, y), g, t.text_dim);
                    }
                });
        });
    if picked.is_none() && !escape {
        // A press elsewhere closes it.
        let away = !opening
            && ctx.input(|i| {
                i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|q| !shown.response.rect.contains(q))
            });
        if !away {
            return Picked::Open;
        }
        return Picked::Closed;
    }
    match picked {
        Some(i) => Picked::Item(i),
        None => Picked::Closed,
    }
}

/// Puts `title` first among the nodes picked last (eight at most).
pub fn remember(recent: &mut Vec<String>, title: &str) {
    recent.retain(|r| r != title);
    recent.insert(0, title.to_owned());
    recent.truncate(8);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, category: &str, keywords: &str) -> PickItem {
        PickItem {
            title: title.to_owned(),
            category: category.to_owned(),
            keywords: keywords.to_owned(),
            ..PickItem::default()
        }
    }

    #[test]
    fn the_search_lists_the_best_matches_first() {
        let items = vec![
            item("Vector3.normalize", "Vector3", "call:Vector3.normalize"),
            item("math.abs", "math", "call:math.abs"),
            item("Set self.speed", "Fields", "setfield"),
            item("Normal", "Input", ""),
            item("absorb", "Misc", ""),
        ];
        // The title itself, then one starting with it, then a word of one starting with it.
        assert_eq!(found(&items, "normal"), vec![3, 0]);
        assert_eq!(found(&items, "abs"), vec![4, 1]);
        // What it's also called, and every word.
        assert_eq!(found(&items, "call:math"), vec![1]);
        assert_eq!(found(&items, "set speed"), vec![2]);
        assert!(found(&items, "nothing").is_empty());
        // And what it is: "setter" finds the setters.
        let mut items = items;
        items[2].kind = Kind::Setter;
        assert_eq!(found(&items, "setter"), vec![2]);
    }

    #[test]
    fn code_in_a_description_drops_its_backticks() {
        let job = doc_job(
            "Called before `update`.",
            Color32::GRAY,
            Color32::WHITE,
            100.0,
        );
        assert_eq!(job.text, "Called before update.");
        assert_eq!(job.sections.len(), 3);
        assert_eq!(job.sections[1].format.color, Color32::WHITE, "the code");
    }

    #[test]
    fn categories_keep_their_groups_together_after_the_recent_ones() {
        let mut items = vec![
            item("a", "Events", ""),
            item("b", "math", ""),
            item("c", "Flow", ""),
        ];
        items[0].group = "Basics".to_owned();
        items[1].group = "Luau".to_owned();
        items[2].group = "Basics".to_owned();
        let cats = categories(&items, &["c".to_owned(), "gone".to_owned()]);
        let names: Vec<&str> = cats.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Recent", "Events", "Flow", "math"]);
        assert_eq!(cats[0].items, vec![2]);
        let mut recent = vec!["x".to_owned(), "y".to_owned()];
        remember(&mut recent, "y");
        assert_eq!(recent, ["y", "x"]);
    }

    #[test]
    fn zoom_steps_come_back_to_100_and_keep_the_point_under_the_pointer() {
        assert_eq!(stepped(0.9, true), 1.0);
        assert_eq!(stepped(1.1, false), 1.0);
        assert!((stepped(1.0, true) - 1.2).abs() < 1e-6);
        assert_eq!(stepped(MAX_ZOOM, true), MAX_ZOOM);
        let (mut pan, mut zoom) = (vec2(10.0, -20.0), 1.0);
        let origin = pos2(100.0, 50.0);
        let at = pos2(400.0, 300.0);
        let graph = |pan: Vec2, zoom: f32| (at - origin) / zoom - pan;
        let before = graph(pan, zoom);
        zoom_about(&mut pan, &mut zoom, 2.0, origin, at);
        assert_eq!(zoom, 2.0);
        assert!((graph(pan, zoom) - before).length() < 1e-4);
    }

    #[test]
    fn framing_puts_the_nodes_in_the_middle() {
        let area = Rect::from_min_size(pos2(100.0, 100.0), vec2(800.0, 600.0));
        let bounds = Rect::from_min_size(pos2(-500.0, 0.0), vec2(200.0, 100.0));
        let (pan, zoom) = framed(bounds, area);
        assert_eq!(zoom, 1.0, "no closer than 100%");
        let middle = area.min + (bounds.center().to_vec2() + pan) * zoom;
        assert!((middle - area.center()).length() < 1e-3);
        let big = Rect::from_min_size(pos2(-100.0, 20.0), vec2(4000.0, 100.0));
        assert!(framed(big, area).1 < 0.25);
        // Opened, a graph that small to fit starts readable, at its top-left.
        assert_eq!(opening(bounds, area), framed(bounds, area));
        let (pan, zoom) = opening(big, area);
        assert_eq!(zoom, 0.5);
        let corner = area.min + (big.min.to_vec2() + pan) * zoom;
        assert!((corner - (area.min + vec2(40.0, 40.0))).length() < 1e-3);
    }
}
