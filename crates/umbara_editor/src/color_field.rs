//! A colour field: a swatch as wide as its row (its picker opens under it, as wide) and, at its right,
//! an eyedropper that picks a colour off the editor's window, a magnifier showing the pixels
//! under the pointer.

use std::sync::Arc;

use egui::color_picker::Alpha;
use egui::ecolor::{Hsva, HsvaGamma};
use egui::{Color32, ColorImage, Id, Rect, Rgba, Sense, Stroke, Ui, pos2, vec2};

use crate::theme::Tokens;

/// The eyedropper's button.
const DROPPER_W: f32 = 22.0;

fn byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A colour's sRGB components (0 to 1, as the engine's colours are), opaque.
pub fn rgb(ui: &mut Ui, rgb: &mut [f32; 3]) -> bool {
    let mut c = Color32::from_rgb(byte(rgb[0]), byte(rgb[1]), byte(rgb[2]));
    if !field(ui, &mut c, Alpha::Opaque) {
        return false;
    }
    *rgb = [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
    true
}

/// A colour's sRGB components and its opacity (0 to 1).
pub fn rgba(ui: &mut Ui, rgba: &mut [f32; 4]) -> bool {
    let [r, g, b, a] = rgba.map(byte);
    let mut c = Color32::from_rgba_unmultiplied(r, g, b, a);
    if !field(ui, &mut c, Alpha::OnlyBlend) {
        return false;
    }
    *rgba = c.to_srgba_unmultiplied().map(|v| f32::from(v) / 255.0);
    true
}

/// A colour as sRGB bytes (alpha too, if `alpha`).
pub fn srgba(ui: &mut Ui, c: &mut Color32, alpha: bool) -> bool {
    field(
        ui,
        c,
        if alpha {
            Alpha::OnlyBlend
        } else {
            Alpha::Opaque
        },
    )
}

fn field(ui: &mut Ui, c: &mut Color32, alpha: Alpha) -> bool {
    let t = Tokens::get(ui.ctx());
    let id = ui.next_auto_id().with("colour-field");
    let mut changed = false;
    let w = (ui.available_width() - DROPPER_W - 4.0).max(40.0);
    let h = ui.spacing().interact_size.y;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        // The swatch: the colour (over a checker where it's see-through).
        let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ColorButton, true, "Edit colour")
        });
        let p = ui.painter();
        if c.a() < 255 {
            let half = Rect::from_min_max(rect.center_top(), rect.right_bottom());
            p.rect_filled(rect, 3.0, Color32::from_gray(200));
            p.rect_filled(half, 0.0, Color32::from_gray(140));
        }
        p.rect_filled(rect, 3.0, *c);
        let stroke = if resp.hovered() {
            t.text_dim
        } else {
            t.field_border
        };
        p.rect_stroke(
            rect,
            3.0,
            Stroke::new(1.0, stroke),
            egui::StrokeKind::Inside,
        );
        let open_id = id.with("open");
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
        if resp.clicked() {
            open = !open;
        }
        if open {
            // As wide as the field (its swatch and eyedropper).
            let width = w + 4.0 + DROPPER_W;
            let area = egui::Area::new(id.with("picker"))
                .order(egui::Order::Foreground)
                .fixed_pos(rect.left_bottom() + vec2(0.0, 4.0))
                .show(ui.ctx(), |ui| {
                    let frame = egui::Frame::popup(ui.style());
                    let inner = (width - frame.total_margin().sum().x).max(120.0);
                    frame.show(ui, |ui| {
                        ui.set_width(inner);
                        changed |= picker(ui, id, c, alpha, inner);
                    });
                });
            // A click outside it (not on the swatch) closes it.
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
        // The eyedropper.
        let (drop_rect, drop) = ui.allocate_exact_size(vec2(DROPPER_W, h), Sense::click());
        let active = dropper_active(ui.ctx()) == Some(id);
        let p = ui.painter();
        let tint = if active || drop.hovered() {
            t.text
        } else {
            t.text_dim
        };
        if drop.hovered() || active {
            p.rect_filled(drop_rect, 3.0, t.hover);
        }
        paint_dropper(p, drop_rect.center(), tint);
        let drop = drop.on_hover_text("Pick a colour from the screen");
        if drop.clicked() {
            start_dropper(ui.ctx(), id);
        }
        if active && let Some(picked) = run_dropper(ui.ctx(), id) {
            *c = if alpha == Alpha::Opaque {
                picked
            } else {
                Color32::from_rgba_unmultiplied(picked.r(), picked.g(), picked.b(), c.a())
            };
            changed = true;
        }
    });
    changed
}

/// The picker under a field, `width` across: the colour's numbers (sRGB bytes) side by side,
/// saturation and value in a box, hue (and alpha) in strips under it.
fn picker(ui: &mut Ui, id: Id, c: &mut Color32, alpha: Alpha, width: f32) -> bool {
    let t = Tokens::get(ui.ctx());
    let hsv_id = id.with("hsv");
    let of = |c: Color32| HsvaGamma::from(Hsva::from_srgba_unmultiplied(c.to_srgba_unmultiplied()));
    // Hue and saturation kept between frames (grey and black have none of their own), while
    // the colour is still the one they made.
    let mut hsv = ui
        .data(|d| d.get_temp::<(Color32, HsvaGamma)>(hsv_id))
        .filter(|(made, _)| made == c)
        .map_or_else(|| of(*c), |(_, hsv)| hsv);
    let mut changed = false;
    let h = ui.spacing().interact_size.y;
    let gap = 4.0;
    ui.spacing_mut().item_spacing = vec2(gap, 6.0);

    // The numbers, sharing the width.
    let mut bytes = c.to_srgba_unmultiplied();
    let n = if alpha == Alpha::Opaque { 3 } else { 4 };
    let each = (width - gap * (n - 1) as f32) / n as f32;
    let mut typed = false;
    ui.horizontal(|ui| {
        for (i, name) in ["R ", "G ", "B ", "A "].into_iter().take(n).enumerate() {
            let field = egui::DragValue::new(&mut bytes[i]).speed(0.5).prefix(name);
            typed |= ui.add_sized([each, h], field).changed();
        }
    });
    if typed {
        hsv = of(Color32::from_rgba_unmultiplied(
            bytes[0], bytes[1], bytes[2], bytes[3],
        ));
        changed = true;
    }

    let opaque = HsvaGamma { a: 1.0, ..hsv };
    // Saturation across, value up.
    let sv_h = (width * 0.6).clamp(100.0, 180.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, sv_h), Sense::click_and_drag());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Saturation and value")
    });
    if let Some(p) = resp.interact_pointer_pos() {
        hsv.s = egui::remap_clamp(p.x, rect.left()..=rect.right(), 0.0..=1.0);
        hsv.v = egui::remap_clamp(p.y, rect.bottom()..=rect.top(), 0.0..=1.0);
        changed = true;
    }
    paint_area(ui, rect, t.field_border, |x, y| HsvaGamma {
        s: x,
        v: y,
        ..opaque
    });
    let at = pos2(
        egui::lerp(rect.left()..=rect.right(), hsv.s),
        egui::lerp(rect.bottom()..=rect.top(), hsv.v),
    );
    let here = Color32::from(HsvaGamma { a: 1.0, ..hsv });
    ui.painter()
        .circle(at, 6.0, here, Stroke::new(1.5, contrast(here)));

    // Hue.
    let (rect, resp) = ui.allocate_exact_size(vec2(width, h), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Hue"));
    if let Some(p) = resp.interact_pointer_pos() {
        hsv.h = egui::remap_clamp(p.x, rect.left()..=rect.right(), 0.0..=1.0);
        changed = true;
    }
    let full = |h: f32| HsvaGamma {
        h,
        s: 1.0,
        v: 1.0,
        a: 1.0,
    };
    paint_area(ui, rect, t.field_border, |x, _| full(x));
    paint_handle(ui, rect, hsv.h, Color32::from(full(hsv.h)));

    // Alpha.
    if alpha == Alpha::Opaque {
        hsv.a = 1.0;
    } else {
        let (rect, resp) = ui.allocate_exact_size(vec2(width, h), Sense::click_and_drag());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Alpha"));
        if let Some(p) = resp.interact_pointer_pos() {
            hsv.a = egui::remap_clamp(p.x, rect.left()..=rect.right(), 0.0..=1.0);
            changed = true;
        }
        let p = ui.painter();
        let cell = rect.height() / 2.0;
        let mut x = rect.left();
        let mut i = 0;
        while x < rect.right() {
            for row in 0..2 {
                let grey = if (i + row) % 2 == 0 { 200 } else { 140 };
                let r = Rect::from_min_max(
                    pos2(x, rect.top() + row as f32 * cell),
                    pos2(
                        (x + cell).min(rect.right()),
                        rect.top() + (row + 1) as f32 * cell,
                    ),
                );
                p.rect_filled(r, 0.0, Color32::from_gray(grey));
            }
            x += cell;
            i += 1;
        }
        paint_area(ui, rect, t.field_border, |x, _| HsvaGamma {
            a: x,
            ..opaque
        });
        paint_handle(ui, rect, hsv.a, here);
    }

    if changed {
        let [r, g, b, a] = Hsva::from(hsv).to_srgba_unmultiplied();
        *c = Color32::from_rgba_unmultiplied(r, g, b, a);
    }
    ui.data_mut(|d| d.insert_temp(hsv_id, (*c, hsv)));
    changed
}

/// `rect` filled with `color_at` (0–1 across, 0–1 up), outlined.
fn paint_area(ui: &Ui, rect: Rect, border: Color32, color_at: impl Fn(f32, f32) -> HsvaGamma) {
    const N: u32 = 24;
    let mut mesh = egui::Mesh::default();
    for yi in 0..=N {
        for xi in 0..=N {
            let (xt, yt) = (xi as f32 / N as f32, yi as f32 / N as f32);
            let pos = pos2(
                egui::lerp(rect.left()..=rect.right(), xt),
                egui::lerp(rect.bottom()..=rect.top(), yt),
            );
            mesh.colored_vertex(pos, Color32::from(color_at(xt, yt)));
            if xi < N && yi < N {
                let a = yi * (N + 1) + xi;
                mesh.add_triangle(a, a + 1, a + N + 1);
                mesh.add_triangle(a + 1, a + N + 1, a + N + 2);
            }
        }
    }
    let p = ui.painter();
    p.add(egui::Shape::mesh(mesh));
    p.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
}

/// A strip's handle at `t` (0–1 across), in `color`.
fn paint_handle(ui: &Ui, rect: Rect, t: f32, color: Color32) {
    let x = egui::lerp(rect.left()..=rect.right(), t);
    let handle = Rect::from_center_size(pos2(x, rect.center().y), vec2(6.0, rect.height() + 4.0));
    let p = ui.painter();
    p.rect_filled(handle, 2.0, color);
    p.rect_stroke(
        handle,
        2.0,
        Stroke::new(1.5, contrast(color)),
        egui::StrokeKind::Middle,
    );
}

/// Black or white, whichever shows on `c`.
fn contrast(c: Color32) -> Color32 {
    if Rgba::from(c).intensity() > 0.5 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// A pipette: a little tube and its bulb, at an angle.
fn paint_dropper(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    let s = Stroke::new(1.5, color);
    p.line_segment([c + vec2(-5.0, 5.0), c + vec2(2.0, -2.0)], s);
    p.line_segment([c + vec2(-3.0, 1.0), c + vec2(-1.0, 3.0)], s);
    p.circle_filled(c + vec2(3.5, -3.5), 2.6, color);
}

fn dropper_id() -> Id {
    Id::new("colour-field-eyedropper")
}

/// The field whose eyedropper is picking, if one is.
fn dropper_active(ctx: &egui::Context) -> Option<Id> {
    ctx.data(|d| d.get_temp::<Id>(dropper_id()))
}

/// Starts picking for field `id`: an image of the window is asked for (it comes in a frame or
/// two).
fn start_dropper(ctx: &egui::Context, id: Id) {
    ctx.data_mut(|d| {
        d.insert_temp(dropper_id(), id);
        d.remove::<Arc<ColorImage>>(dropper_id().with("shot"));
    });
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
}

fn stop_dropper(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.remove::<Id>(dropper_id());
        d.remove::<Arc<ColorImage>>(dropper_id().with("shot"));
    });
}

/// The pixel of `shot` under `pos` (points).
fn pixel(shot: &ColorImage, pos: egui::Pos2, ppp: f32) -> Option<Color32> {
    let x = (pos.x * ppp).floor() as i64;
    let y = (pos.y * ppp).floor() as i64;
    let [w, h] = shot.size;
    (x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h)
        .then(|| shot.pixels[y as usize * w + x as usize])
}

/// While picking: the window's image taken, a magnifier at the pointer, the colour under it
/// picked on a click (Escape or a right click: no colour). Returns what was picked.
fn run_dropper(ctx: &egui::Context, id: Id) -> Option<Color32> {
    let shot_id = dropper_id().with("shot");
    // The image, once it's come.
    let came = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    });
    if let Some(image) = came {
        ctx.data_mut(|d| d.insert_temp(shot_id, image));
    }
    let shot: Option<Arc<ColorImage>> = ctx.data(|d| d.get_temp(shot_id));
    ctx.request_repaint();
    let screen = ctx.content_rect();
    let ppp = ctx.pixels_per_point();
    let mut picked = None;
    // Over everything, catching the click that picks.
    egui::Area::new(id.with("eyedropper-cover"))
        .order(egui::Order::Tooltip)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let resp = ui.allocate_rect(screen, Sense::click());
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            let Some(pos) = resp.hover_pos().or(ui.input(|i| i.pointer.latest_pos())) else {
                return;
            };
            let Some(shot) = &shot else {
                return;
            };
            // The magnifier: 11 × 11 pixels around the pointer, the middle one outlined.
            const N: i32 = 11;
            const CELL: f32 = 8.0;
            let size = N as f32 * CELL;
            let mut at = pos + vec2(18.0, 18.0);
            if at.x + size > screen.max.x {
                at.x = pos.x - 18.0 - size;
            }
            if at.y + size + 22.0 > screen.max.y {
                at.y = pos.y - 18.0 - size - 22.0;
            }
            let p = ui.painter();
            let frame = Rect::from_min_size(at, vec2(size, size));
            p.rect_filled(frame.expand(2.0), 3.0, Color32::from_gray(30));
            for dy in 0..N {
                for dx in 0..N {
                    let sample = pos + vec2((dx - N / 2) as f32, (dy - N / 2) as f32) / ppp;
                    let colour = pixel(shot, sample, ppp).unwrap_or(Color32::BLACK);
                    let cell = Rect::from_min_size(
                        pos2(at.x + dx as f32 * CELL, at.y + dy as f32 * CELL),
                        vec2(CELL, CELL),
                    );
                    p.rect_filled(cell, 0.0, colour);
                }
            }
            let middle = Rect::from_min_size(
                pos2(at.x + (N / 2) as f32 * CELL, at.y + (N / 2) as f32 * CELL),
                vec2(CELL, CELL),
            );
            p.rect_stroke(
                middle,
                0.0,
                Stroke::new(1.5, Color32::WHITE),
                egui::StrokeKind::Outside,
            );
            let under = pixel(shot, pos, ppp).unwrap_or(Color32::BLACK);
            let label = format!("#{:02X}{:02X}{:02X}", under.r(), under.g(), under.b());
            let strip = Rect::from_min_size(frame.left_bottom() + vec2(0.0, 4.0), vec2(size, 18.0));
            p.rect_filled(strip, 3.0, Color32::from_gray(30));
            p.rect_filled(
                Rect::from_min_size(strip.min + vec2(3.0, 3.0), vec2(12.0, 12.0)),
                2.0,
                under,
            );
            p.text(
                strip.min + vec2(20.0, 9.0),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::monospace(11.0),
                Color32::WHITE,
            );
            if resp.clicked() {
                picked = Some(under);
            }
        });
    let cancel = ctx.input(|i| {
        i.key_pressed(egui::Key::Escape) || i.pointer.button_pressed(egui::PointerButton::Secondary)
    });
    if picked.is_some() || cancel {
        stop_dropper(ctx);
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pixels are read where the pointer is, at the screen's scale; off the image, none.
    #[test]
    fn the_eyedropper_reads_the_pixel_under_the_pointer() {
        let mut shot = ColorImage::filled([4, 2], Color32::BLACK);
        shot.pixels[4 + 3] = Color32::RED;
        assert_eq!(pixel(&shot, pos2(1.6, 0.6), 2.0), Some(Color32::RED));
        assert_eq!(pixel(&shot, pos2(0.0, 0.0), 2.0), Some(Color32::BLACK));
        assert_eq!(pixel(&shot, pos2(5.0, 0.0), 2.0), None);
    }

    /// The picker spans its field: its box and strips are as wide as the swatch and eyedropper
    /// together, and a click in the box picks the colour there.
    #[test]
    fn the_picker_is_as_wide_as_its_field() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let mut h = Harness::builder()
            .with_size(vec2(420.0, 520.0))
            .build_ui_state(
                |ui, c: &mut Color32| {
                    srgba(ui, c, true);
                },
                Color32::from_rgb(224, 228, 233),
            );
        h.run();
        let swatch = h.get_by_label("Edit colour").rect();
        h.get_by_label("Edit colour").click();
        h.run();
        h.run();
        let field = swatch.width() + 4.0 + DROPPER_W;
        for name in ["Saturation and value", "Hue", "Alpha"] {
            let r = h.get_by_label(name).rect();
            assert!(
                r.width() > field - 24.0 && r.width() <= field,
                "{name}: {} across, the field {field}",
                r.width()
            );
            assert!(
                (r.left() - swatch.left()).abs() < 12.0,
                "{name} under the field"
            );
        }
        // The box's middle: half saturated, half bright.
        h.get_by_label("Saturation and value").click();
        h.run();
        let c = *h.state();
        assert_ne!(c, Color32::from_rgb(224, 228, 233), "picked");
        assert!(c.r() < 128 && c.b() > c.r(), "{c:?}");
    }
}
