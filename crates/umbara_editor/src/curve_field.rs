//! Curve and gradient fields: a preview as wide as the row, and under it (when clicked) an
//! editor: a curve's keys dragged on a graph (double-click adds one, right-click removes it),
//! a gradient's keys dragged along its bar, the selected one's colour and opacity set below.

use egui::{Color32, Id, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use umbara_scene::components::Color;
use umbara_scene::curves::{Curve, CurveKey, Gradient, GradientKey};

use crate::theme::Tokens;

/// An sRGB colour and its opacity.
fn to32(c: Color, a: f32) -> Color32 {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(b(c.r), b(c.g), b(c.b), b(a))
}

/// Opens and closes a popup under `rect` (a click on `resp` toggles it; a click outside it
/// or Escape closes it). Returns what `show` returned while open.
fn popup<R>(
    ui: &Ui,
    id: Id,
    rect: Rect,
    clicked: bool,
    show: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let open_id = id.with("open");
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
    if clicked {
        open = !open;
    }
    let mut out = None;
    if open {
        let area = egui::Area::new(id.with("popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.left_bottom() + vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| out = Some(show(ui)));
            });
        let outside = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area.response.rect.contains(p) && !rect.contains(p))
        });
        if outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
    }
    ui.data_mut(|d| d.insert_temp(open_id, open));
    out
}

/// Where a curve is drawn: its times and values to the graph's points and back.
struct Frame {
    rect: Rect,
    t: (f32, f32),
    v: (f32, f32),
}

impl Frame {
    fn of(c: &Curve, rect: Rect) -> Frame {
        let t0 = c.keys.iter().map(|k| k.time).fold(0.0f32, f32::min);
        let t1 = c.keys.iter().map(|k| k.time).fold(1.0f32, f32::max);
        let (lo, hi) = c.range();
        let pad = (hi - lo) * 0.1;
        Frame {
            rect,
            t: (t0, t1.max(t0 + 1e-3)),
            v: (lo - pad, hi + pad),
        }
    }

    fn point(&self, t: f32, v: f32) -> Pos2 {
        pos2(
            self.rect.left() + (t - self.t.0) / (self.t.1 - self.t.0) * self.rect.width(),
            self.rect.bottom() - (v - self.v.0) / (self.v.1 - self.v.0) * self.rect.height(),
        )
    }

    fn key(&self, p: Pos2) -> (f32, f32) {
        (
            self.t.0 + (p.x - self.rect.left()) / self.rect.width() * (self.t.1 - self.t.0),
            self.v.0 + (self.rect.bottom() - p.y) / self.rect.height() * (self.v.1 - self.v.0),
        )
    }
}

fn paint_curve(ui: &Ui, c: &Curve, f: &Frame, color: Color32) {
    let n = 64;
    let points: Vec<Pos2> = (0..=n)
        .map(|i| {
            let t = f.t.0 + (f.t.1 - f.t.0) * i as f32 / n as f32;
            f.point(t, c.evaluate(t))
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(1.5, color)));
}

/// A curve field. Returns whether it changed.
pub fn curve(ui: &mut Ui, c: &mut Curve) -> bool {
    let t = Tokens::get(ui.ctx());
    let id = ui.next_auto_id().with("curve-field");
    let h = ui.spacing().interact_size.y;
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width().max(40.0), h), Sense::click());
    ui.painter().rect_filled(rect, 3.0, t.field);
    paint_curve(ui, c, &Frame::of(c, rect.shrink2(vec2(4.0, 3.0))), t.accent);
    let stroke = if resp.hovered() {
        t.text_dim
    } else {
        t.field_border
    };
    ui.painter().rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Curve"));
    let resp = resp.on_hover_text("Edit the curve");
    popup(ui, id, rect, resp.clicked(), |ui| curve_editor(ui, id, c)).unwrap_or(false)
}

fn curve_editor(ui: &mut Ui, id: Id, c: &mut Curve) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut changed = false;
    let (rect, resp) = ui.allocate_exact_size(vec2(320.0, 160.0), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Curve keys"));
    ui.painter().rect_filled(rect, 3.0, t.field);
    let graph = rect.shrink(8.0);
    let f = Frame::of(c, graph);
    // The 0 and 1 lines, faint.
    for v in [0.0, 1.0] {
        if (f.v.0..=f.v.1).contains(&v) {
            let y = f.point(0.0, v).y;
            ui.painter()
                .hline(graph.x_range(), y, Stroke::new(1.0, t.separator));
        }
    }
    paint_curve(ui, c, &f, t.accent);
    let drag_id = id.with("dragging");
    let mut dragging: Option<usize> = ui.data(|d| d.get_temp(drag_id)).flatten();
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    let near = |p: Pos2, c: &Curve| {
        c.keys
            .iter()
            .enumerate()
            .map(|(i, k)| (i, f.point(k.time, k.value).distance(p)))
            .filter(|(_, d)| *d < 8.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    if resp.drag_started()
        && let Some(p) = pointer
    {
        dragging = near(p, c);
    }
    if let (Some(i), Some(p)) = (dragging, pointer)
        && resp.dragged()
        && let Some(k) = c.keys.get_mut(i)
    {
        let (time, value) = f.key(p.clamp(graph.min, graph.max));
        *k = CurveKey { time, value };
        changed = true;
    }
    if resp.drag_stopped() {
        dragging = None;
    }
    ui.data_mut(|d| d.insert_temp(drag_id, dragging));
    if resp.double_clicked()
        && let Some(p) = pointer
        && near(p, c).is_none()
    {
        let (time, value) = f.key(p);
        c.keys.push(CurveKey { time, value });
        changed = true;
    }
    if resp.secondary_clicked()
        && let Some(i) = pointer.and_then(|p| near(p, c))
        && c.keys.len() > 1
    {
        c.keys.remove(i);
        changed = true;
    }
    for (i, k) in c.keys.iter().enumerate() {
        let p = f.point(k.time, k.value);
        let on = dragging == Some(i) || pointer.is_some_and(|q| q.distance(p) < 8.0);
        ui.painter().circle_filled(
            p,
            if on { 5.0 } else { 4.0 },
            if on { t.text } else { t.accent },
        );
    }
    let _ = resp.on_hover_text("Drag the keys; double-click adds one, right-click removes it");
    ui.add_space(4.0);
    changed |= ui.checkbox(&mut c.smooth, "Smooth").changed();
    let mut remove = None;
    egui::Grid::new(id.with("keys"))
        .num_columns(3)
        .show(ui, |ui| {
            for (i, k) in c.keys.iter_mut().enumerate() {
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut k.time)
                            .speed(0.01)
                            .prefix("time "),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::DragValue::new(&mut k.value)
                            .speed(0.01)
                            .prefix("value "),
                    )
                    .changed();
                if ui
                    .small_button("×")
                    .on_hover_text("Remove this key")
                    .clicked()
                {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = remove.filter(|_| c.keys.len() > 1) {
        c.keys.remove(i);
        changed = true;
    }
    changed
}

/// A gradient's colours along `rect` (over a checker where it's see-through).
fn paint_gradient(ui: &Ui, g: &Gradient, rect: Rect) {
    let p = ui.painter();
    let cell = (rect.height() / 2.0).max(2.0);
    let mut x = rect.left();
    let mut dark = false;
    while x < rect.right() {
        let w = cell.min(rect.right() - x);
        for (row, top) in [(0, rect.top()), (1, rect.top() + cell)] {
            let shade = if dark ^ (row == 1) { 150 } else { 205 };
            p.rect_filled(
                Rect::from_min_size(pos2(x, top), vec2(w, cell.min(rect.bottom() - top))),
                0.0,
                Color32::from_gray(shade),
            );
        }
        dark = !dark;
        x += cell;
    }
    let n = 48;
    for i in 0..n {
        let (a, b) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
        let (c, alpha) = g.evaluate((a + b) * 0.5);
        let r = Rect::from_min_max(
            pos2(rect.left() + a * rect.width(), rect.top()),
            pos2(rect.left() + b * rect.width() + 0.5, rect.bottom()),
        );
        p.rect_filled(r, 0.0, to32(c, alpha));
    }
}

/// A gradient field. Returns whether it changed.
pub fn gradient(ui: &mut Ui, g: &mut Gradient) -> bool {
    let t = Tokens::get(ui.ctx());
    let id = ui.next_auto_id().with("gradient-field");
    let h = ui.spacing().interact_size.y;
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width().max(40.0), h), Sense::click());
    paint_gradient(ui, g, rect.shrink(2.0));
    let stroke = if resp.hovered() {
        t.text_dim
    } else {
        t.field_border
    };
    ui.painter().rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Gradient"));
    let resp = resp.on_hover_text("Edit the gradient");
    popup(ui, id, rect, resp.clicked(), |ui| {
        gradient_editor(ui, id, g)
    })
    .unwrap_or(false)
}

fn gradient_editor(ui: &mut Ui, id: Id, g: &mut Gradient) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut changed = false;
    ui.set_width(300.0);
    let (rect, _) = ui.allocate_exact_size(vec2(300.0, 24.0), Sense::hover());
    paint_gradient(ui, g, rect);
    // The keys, under the bar: drag them along it; a click selects one.
    let (strip, resp) = ui.allocate_exact_size(vec2(300.0, 14.0), Sense::click_and_drag());
    let sel_id = id.with("selected");
    let mut selected: usize = ui.data(|d| d.get_temp(sel_id)).unwrap_or(0);
    let x_of = |time: f32| strip.left() + time.clamp(0.0, 1.0) * strip.width();
    let pointer = resp.interact_pointer_pos();
    if (resp.drag_started() || resp.clicked())
        && let Some(p) = pointer
        && let Some(i) = g
            .keys
            .iter()
            .enumerate()
            .map(|(i, k)| (i, (x_of(k.time) - p.x).abs()))
            .filter(|(_, d)| *d < 8.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    {
        selected = i;
    }
    if resp.dragged()
        && let Some(p) = pointer
        && let Some(k) = g.keys.get_mut(selected)
    {
        k.time = ((p.x - strip.left()) / strip.width()).clamp(0.0, 1.0);
        changed = true;
    }
    for (i, k) in g.keys.iter().enumerate() {
        let x = x_of(k.time);
        let tip = pos2(x, strip.top());
        let shape = vec![
            tip,
            pos2(x - 5.0, strip.bottom()),
            pos2(x + 5.0, strip.bottom()),
        ];
        let edge = if i == selected { t.accent } else { t.text_dim };
        ui.painter().add(egui::Shape::convex_polygon(
            shape,
            to32(k.color, 1.0),
            Stroke::new(1.5, edge),
        ));
    }
    selected = selected.min(g.keys.len().saturating_sub(1));
    ui.data_mut(|d| d.insert_temp(sel_id, selected));
    ui.add_space(4.0);
    if let Some(k) = g.keys.get_mut(selected) {
        egui::Grid::new(id.with("key"))
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Colour");
                let mut rgb = [k.color.r, k.color.g, k.color.b];
                if crate::color_field::rgb(ui, &mut rgb) {
                    k.color = Color::rgb(rgb[0], rgb[1], rgb[2]);
                    changed = true;
                }
                ui.end_row();
                ui.label("Opacity");
                changed |= ui
                    .add(egui::Slider::new(&mut k.opacity, 0.0..=1.0))
                    .changed();
                ui.end_row();
                ui.label("Time");
                changed |= ui.add(egui::Slider::new(&mut k.time, 0.0..=1.0)).changed();
                ui.end_row();
            });
    }
    ui.horizontal(|ui| {
        if ui.button("Add Key").clicked() {
            let time = g.keys.get(selected).map_or(0.5, |k| {
                if k.time < 0.5 {
                    k.time + 0.25
                } else {
                    k.time - 0.25
                }
            });
            let (color, opacity) = g.evaluate(time);
            g.keys.push(GradientKey {
                time,
                color,
                opacity,
            });
            ui.data_mut(|d| d.insert_temp(sel_id, g.keys.len() - 1));
            changed = true;
        }
        if g.keys.len() > 1 && ui.button("Remove Key").clicked() {
            g.keys.remove(selected.min(g.keys.len() - 1));
            changed = true;
        }
    });
    changed
}
