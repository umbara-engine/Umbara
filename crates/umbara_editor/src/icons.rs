//! Lucide icons (ISC, see `assets/icons/LICENSE-lucide.txt`), embedded as SVG, recoloured to
//! white, rasterised by egui_extras at the on-screen size and tinted per use: no Unicode
//! glyphs, which half the time render as boxes.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use egui::{Color32, Rect, Response, Sense, Ui, Vec2, load::Bytes};

use crate::theme::Tokens;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_str!(concat!("../assets/icons/", $name, ".svg")))),*]
    };
}

const SOURCES: &[(&str, &str)] = icons![
    "activity",
    "arrow-left",
    "arrow-up",
    "box",
    "camera",
    "chevron-down",
    "chevron-right",
    "circle-check",
    "circle-x",
    "clapperboard",
    "clipboard-paste",
    "copy",
    "download",
    "ellipsis",
    "eye",
    "eye-off",
    "file",
    "file-code",
    "file-text",
    "files",
    "folder",
    "folder-open",
    "folder-plus",
    "gamepad-2",
    "globe",
    "grid-3x3",
    "hand",
    "image",
    "info",
    "lightbulb",
    "list-tree",
    "lock",
    "lock-open",
    "magnet",
    "maximize-2",
    "minimize-2",
    "minus",
    "monitor",
    "mouse-pointer-2",
    "mouse-pointer-off",
    "move",
    "music",
    "package",
    "palette",
    "panel-left",
    "pause",
    "mountain",
    "flatten",
    "waves",
    "paintbrush",
    "play",
    "plus",
    "refresh-cw",
    "rotate-cw",
    "route",
    "workflow",
    "save",
    "scale",
    "scan",
    "scroll-text",
    "text-align-center",
    "text-align-end",
    "text-align-justify",
    "text-align-start",
    "text-valign-bottom",
    "text-valign-middle",
    "text-valign-top",
    "search",
    "settings",
    "sliders-horizontal",
    "sparkles",
    "square-plus",
    "square-terminal",
    "step-forward",
    "sun",
    "transform",
    "trash-2",
    "triangle-alert",
    "type",
    "upload",
    "video",
    "volume-2",
    "volume-x",
    "x",
];

fn white_icons() -> &'static HashMap<&'static str, Arc<[u8]>> {
    static MAP: OnceLock<HashMap<&'static str, Arc<[u8]>>> = OnceLock::new();
    MAP.get_or_init(|| {
        SOURCES
            .iter()
            .map(|(name, svg)| {
                let white = svg.replace("currentColor", "#ffffff");
                (*name, Arc::from(white.into_bytes().into_boxed_slice()))
            })
            .collect()
    })
}

/// An egui image for an icon, tinted. Unknown names give an empty image.
pub fn image(name: &str, size: f32, tint: Color32) -> egui::Image<'static> {
    let bytes = white_icons()
        .get(name)
        .cloned()
        .unwrap_or_else(|| Arc::from(Vec::new().into_boxed_slice()));
    egui::Image::from_bytes(format!("bytes://icons/{name}.svg"), Bytes::Shared(bytes))
        .fit_to_exact_size(Vec2::splat(size))
        .tint(tint)
}

/// Paints an icon centred in `rect`.
pub fn paint(ui: &Ui, rect: Rect, name: &str, size: f32, tint: Color32) {
    let r = Rect::from_center_size(rect.center(), Vec2::splat(size));
    image(name, size, tint).paint_at(ui, r);
}

/// A small square icon-only button (rows, panel headers).
/// A list's entry: an icon and a label across the row, highlighted under the pointer.
pub fn text_button_with_icon(ui: &mut Ui, icon: &str, tint: Color32, text: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, t.hover);
    }
    paint(
        ui,
        Rect::from_center_size(
            rect.left_center() + egui::vec2(12.0, 0.0),
            Vec2::splat(13.0),
        ),
        icon,
        13.0,
        tint,
    );
    ui.painter().with_clip_rect(rect).text(
        rect.left_center() + egui::vec2(26.0, 0.0),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(12.5),
        t.text,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn small_button(ui: &mut Ui, icon: &str, tooltip: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, t.radius_sm, t.pressed);
    }
    let tint = if !ui.is_enabled() {
        t.text_faint
    } else if resp.hovered() {
        t.text
    } else {
        t.icon
    };
    paint(ui, rect, icon, 14.0, tint);
    // Named by what it does, for screen readers (and the tests).
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    resp.on_hover_text(tooltip)
}

/// A red cross taking an element out of its list (an inspector's array, an event's calls).
pub fn remove_button(ui: &mut Ui, tooltip: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, t.radius_sm, t.danger.gamma_multiply(0.18));
    }
    let tint = if ui.is_enabled() {
        t.danger
    } else {
        t.text_faint
    };
    paint(ui, rect, "x", 14.0, tint);
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), tooltip)
    });
    resp.on_hover_text(tooltip)
}

/// An icon laid out inline, like a label.
pub fn inline(ui: &mut Ui, name: &str, size: f32, tint: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint(ui, rect, name, size, tint);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_an_svg() {
        for (name, svg) in SOURCES {
            assert!(svg.contains("<svg"), "{name}");
            assert!(svg.contains("currentColor"), "{name} can't be tinted");
        }
    }
}
