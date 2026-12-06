//! A script's `Graph` field: the lines its `draw` returned, each unit to its own scale (a
//! torque and a power share the graph; a car's gears, all in one unit, compare), their peaks
//! named above it, the values under the pointer shown while it's over it, and its caption
//! under it.

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use umbara_script::{Graph, GraphLine};

use crate::theme::{self, Tokens};

/// The colours of lines that don't name one.
fn palette(t: &Tokens, k: usize) -> Color32 {
    let colors = [
        t.accent,
        Color32::from_rgb(235, 140, 60),
        t.success,
        Color32::from_rgb(200, 110, 220),
        t.danger,
    ];
    colors[k % colors.len()]
}

fn color_of(t: &Tokens, line: &GraphLine, k: usize) -> Color32 {
    line.color.map_or_else(
        || palette(t, k),
        |c| {
            let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            Color32::from_rgb(b(c.r), b(c.g), b(c.b))
        },
    )
}

/// A number as short as it reads well.
pub fn short(v: f32) -> String {
    let a = v.abs();
    if a >= 100.0 {
        format!("{v:.0}")
    } else if a >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

fn with_unit(v: f32, unit: &str) -> String {
    if unit.is_empty() {
        short(v)
    } else {
        format!("{} {unit}", short(v))
    }
}

/// A line's value at `x` (straight between its points, held past its ends).
fn value_at(points: &[[f32; 2]], x: f32) -> Option<f32> {
    let first = points.first()?;
    let last = points.last()?;
    if x <= first[0] {
        return Some(first[1]);
    }
    if x >= last[0] {
        return Some(last[1]);
    }
    let i = points.partition_point(|p| p[0] < x).max(1);
    let (a, b) = (points[i - 1], points[i]);
    let s = if b[0] > a[0] {
        (x - a[0]) / (b[0] - a[0])
    } else {
        0.0
    };
    Some(a[1] + (b[1] - a[1]) * s)
}

/// A line's highest point.
fn peak(points: &[[f32; 2]]) -> Option<[f32; 2]> {
    points.iter().copied().max_by(|a, b| a[1].total_cmp(&b[1]))
}

/// The scale of the lines in `unit`: from 0 (or their lowest, below 0) to a little over their
/// highest.
fn scale_of(lines: &[GraphLine], unit: &str) -> (f32, f32) {
    let ys = || {
        lines
            .iter()
            .filter(move |l| l.unit == unit)
            .flat_map(|l| l.points.iter().map(|p| p[1]))
    };
    let lo = ys().fold(0.0f32, f32::min);
    let hi = ys().fold(lo + 1e-6, f32::max);
    (lo, lo + (hi - lo) * 1.08)
}

/// The graph (or why it couldn't be drawn), `height` pixels tall, under its name.
pub fn show(ui: &mut Ui, name: &str, graph: &Result<Graph, String>, height: f32) {
    let t = Tokens::get(ui.ctx());
    ui.add_space(4.0);
    ui.label(
        RichText::new(name)
            .font(theme::semibold(11.5))
            .color(t.text),
    );
    let g = match graph {
        Ok(g) => g,
        Err(e) => {
            ui.add(egui::Label::new(RichText::new(e).size(11.5).color(t.danger)).wrap());
            return;
        }
    };
    // Each line's peak: where and how high.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        for (k, line) in g.lines.iter().enumerate() {
            let Some(p) = peak(&line.points) else {
                continue;
            };
            let c = color_of(&t, line, k);
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(r.shrink(1.0), 2.0, c);
            let at = with_unit(p[0], &g.x_unit);
            ui.label(
                RichText::new(format!(
                    "{} {} at {at}",
                    line.name,
                    with_unit(p[1], &line.unit)
                ))
                .size(11.0)
                .color(t.text_dim),
            );
        }
    });
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, t.radius_sm, t.field);
    painter.rect_stroke(
        rect,
        t.radius_sm,
        Stroke::new(1.0, t.field_border),
        egui::StrokeKind::Inside,
    );
    let plot = Rect::from_min_max(rect.min + vec2(8.0, 8.0), rect.max - vec2(8.0, 20.0));
    let xs = g.lines.iter().flat_map(|l| l.points.iter().map(|p| p[0]));
    let (x0, x1) = xs.fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| {
        (a.min(x), b.max(x))
    });
    if !(x0.is_finite() && x1.is_finite()) {
        return;
    }
    let x1 = x1.max(x0 + 1e-6);
    let to_x = |x: f32| plot.left() + (x - x0) / (x1 - x0) * plot.width();
    let scale = |line: &GraphLine| scale_of(&g.lines, &line.unit);
    let grid = Stroke::new(1.0, t.separator);
    for k in 1..4 {
        let y = plot.top() + plot.height() * k as f32 / 4.0;
        painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], grid);
    }
    painter.line_segment(
        [plot.left_bottom(), plot.right_bottom()],
        Stroke::new(1.0, t.text_faint),
    );
    // x along the bottom: its ends and middle.
    for (s, align) in [
        (0.0, egui::Align2::LEFT_TOP),
        (0.5, egui::Align2::CENTER_TOP),
        (1.0, egui::Align2::RIGHT_TOP),
    ] {
        let x = x0 + (x1 - x0) * s;
        painter.text(
            pos2(to_x(x), plot.bottom() + 3.0),
            align,
            with_unit(x, &g.x_unit),
            egui::FontId::proportional(10.0),
            t.text_faint,
        );
    }
    for (k, line) in g.lines.iter().enumerate() {
        let (lo, hi) = scale(line);
        let to_y = |y: f32| plot.bottom() - (y - lo) / (hi - lo) * plot.height();
        let c = color_of(&t, line, k);
        let pts: Vec<Pos2> = line
            .points
            .iter()
            .map(|p| pos2(to_x(p[0]), to_y(p[1])))
            .collect();
        painter.add(egui::Shape::line(pts, Stroke::new(1.8, c)));
        if let Some(p) = peak(&line.points) {
            painter.circle_filled(pos2(to_x(p[0]), to_y(p[1])), 3.0, c);
        }
    }
    // The values under the pointer.
    if let Some(hover) = resp.hover_pos().filter(|p| plot.x_range().contains(p.x)) {
        let x = x0 + (hover.x - plot.left()) / plot.width() * (x1 - x0);
        painter.line_segment(
            [pos2(hover.x, plot.top()), pos2(hover.x, plot.bottom())],
            Stroke::new(1.0, t.text_faint),
        );
        let mut text = with_unit(x, &g.x_unit);
        for (k, line) in g.lines.iter().enumerate() {
            if let Some(y) = value_at(&line.points, x) {
                let (lo, hi) = scale(line);
                let c = color_of(&t, line, k);
                painter.circle_filled(
                    pos2(
                        hover.x,
                        plot.bottom() - (y - lo) / (hi - lo) * plot.height(),
                    ),
                    3.0,
                    c,
                );
                text.push_str(&format!("\n{}: {}", line.name, with_unit(y, &line.unit)));
            }
        }
        resp.on_hover_text_at_pointer(text);
    }
    if let Some(caption) = &g.caption {
        ui.add(egui::Label::new(RichText::new(caption).size(11.5).color(t.text_dim)).wrap());
    }
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_read_between_and_past_their_points() {
        let pts = [[0.0, 0.0], [1.0, 10.0], [3.0, 30.0]];
        assert_eq!(value_at(&pts, -1.0), Some(0.0));
        assert_eq!(value_at(&pts, 0.5), Some(5.0));
        assert_eq!(value_at(&pts, 2.0), Some(20.0));
        assert_eq!(value_at(&pts, 9.0), Some(30.0));
        assert_eq!(value_at(&[], 1.0), None);
        assert_eq!(peak(&pts), Some([3.0, 30.0]));
        assert_eq!(short(612.4), "612");
        assert_eq!(short(12.34), "12.3");
        assert_eq!(short(0.5), "0.50");
        let line = |unit: &str, top: f32| GraphLine {
            name: String::new(),
            unit: unit.to_owned(),
            color: None,
            points: vec![[0.0, 0.0], [1.0, top]],
        };
        let lines = [line("kN", 10.0), line("kN", 5.0), line("CV", 600.0)];
        let (_, kn) = scale_of(&lines, "kN");
        let (_, cv) = scale_of(&lines, "CV");
        assert!((kn - 10.8).abs() < 1e-3, "one scale for a unit: {kn}");
        assert!((cv - 648.0).abs() < 1e-2, "its own for another: {cv}");
    }
}
