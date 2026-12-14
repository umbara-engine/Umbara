//! The asset chooser: a window over the editor where an asset field's choices are searched
//! and picked, as tiles with their thumbnails (as the Project panel shows them) or as a list.
//! Typing filters by name and folder; Enter picks the first match, Escape closes. Entity
//! fields use it too, as a list (their "folders" are their parents).

use std::path::PathBuf;
use std::sync::Arc;

use egui::{Color32, Id, Rect, RichText, Sense, Ui, pos2, vec2};

use crate::icons;
use crate::theme::{self, Tokens};
use crate::widgets;

/// The Project panel's thumbnails, as the editor last shared them with the chooser.
pub(crate) type Thumbs = Arc<std::collections::HashMap<PathBuf, (egui::TextureId, bool)>>;

/// Where the editor puts the thumbnails for the chooser (in egui's memory).
pub(crate) fn thumbs_id() -> Id {
    Id::new("asset-chooser-thumbs")
}

/// Where the chooser asks for the thumbnails it lacks (files), for the editor to make.
pub(crate) fn wanted_id() -> Id {
    Id::new("asset-chooser-wanted")
}

/// One choice: what the field holds, its name, and its file (for its thumbnail and folder).
pub(crate) struct Choice {
    pub value: String,
    pub name: String,
    pub path: Option<PathBuf>,
    /// Its icon, when it isn't a file's (an entity's): no thumbnail.
    pub icon: Option<&'static str>,
}

/// What's typed in the search, against a choice: every word in its name or its folder.
pub(crate) fn matches(search: &str, c: &Choice) -> bool {
    let hay = format!(
        "{} {}",
        c.name.to_lowercase(),
        c.path
            .as_ref()
            .map(|p| p.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    );
    search
        .split_whitespace()
        .all(|w| hay.contains(&w.to_lowercase()))
}

const TILE: egui::Vec2 = egui::vec2(88.0, 96.0);
const ROW_H: f32 = 24.0;

/// The chooser's window while it's open (`open` set by the field's click), as tiles or a
/// list (as last chosen). Returns the value picked, if one was.
pub(crate) fn show(
    ui: &Ui,
    id: Id,
    title: &str,
    icon: &str,
    current: &str,
    choices: &[Choice],
    open: &mut bool,
) -> Option<String> {
    chooser(ui, id, title, icon, current, choices, open, true)
}

/// [`show`], always as a list.
pub(crate) fn show_list(
    ui: &Ui,
    id: Id,
    title: &str,
    icon: &str,
    current: &str,
    choices: &[Choice],
    open: &mut bool,
) -> Option<String> {
    chooser(ui, id, title, icon, current, choices, open, false)
}

#[allow(clippy::too_many_arguments)]
fn chooser(
    ui: &Ui,
    id: Id,
    title: &str,
    icon: &str,
    current: &str,
    choices: &[Choice],
    open: &mut bool,
    tiles: bool,
) -> Option<String> {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let search_id = id.with("search");
    let grid_id = Id::new("asset-chooser-grid");
    let mut search: String = ctx.data(|d| d.get_temp(search_id)).unwrap_or_default();
    let mut grid: bool = tiles && ctx.data_mut(|d| *d.get_persisted_mut_or(grid_id, true));
    let thumbs: Option<Thumbs> = ctx.data(|d| d.get_temp(thumbs_id()));
    let mut wanted: Vec<PathBuf> = Vec::new();
    let mut picked = None;
    let shown: Vec<&Choice> = choices.iter().filter(|c| matches(&search, c)).collect();
    let resp = egui::Modal::new(id.with("modal"))
        .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(14)))
        .show(&ctx, |ui| {
            ui.set_width(560.0);
            ui.horizontal(|ui| {
                icons::paint(
                    ui,
                    Rect::from_min_size(ui.cursor().min, vec2(16.0, 18.0)),
                    icon,
                    15.0,
                    t.icon,
                );
                ui.add_space(20.0);
                ui.label(RichText::new(title).font(theme::semibold(14.0)));
                ui.label(
                    RichText::new(format!("{} of {}", shown.len(), choices.len()))
                        .size(11.5)
                        .color(t.text_faint),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icons::small_button(ui, "x", "Close").clicked() {
                        *open = false;
                    }
                    let (other, tip) = if grid {
                        ("list-tree", "Show as a list")
                    } else {
                        ("grid-3x3", "Show as tiles")
                    };
                    if tiles && icons::small_button(ui, other, tip).clicked() {
                        grid = !grid;
                    }
                });
            });
            ui.add_space(6.0);
            let edit =
                widgets::search_field(ui, &mut search, "Search by name or folder", f32::INFINITY);
            if !edit.has_focus() && ui.data(|d| d.get_temp::<bool>(id.with("focused")).is_none()) {
                edit.request_focus();
                ui.data_mut(|d| d.insert_temp(id.with("focused"), true));
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                picked = shown.first().map(|c| c.value.clone());
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .max_height(380.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if shown.is_empty() {
                        ui.add_space(20.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new("Nothing matches").color(t.text_faint));
                        });
                        return;
                    }
                    if grid {
                        let per_row = ((ui.available_width() / TILE.x).floor() as usize).max(1);
                        for row in shown.chunks(per_row) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for c in row {
                                    if tile(ui, c, current, icon, thumbs.as_ref(), &mut wanted) {
                                        picked = Some(c.value.clone());
                                    }
                                }
                            });
                        }
                    } else {
                        for c in &shown {
                            if list_row(ui, c, current, icon, thumbs.as_ref(), &mut wanted) {
                                picked = Some(c.value.clone());
                            }
                        }
                    }
                });
        });
    if resp.should_close() || picked.is_some() {
        *open = false;
    }
    if !*open {
        ctx.data_mut(|d| {
            d.remove::<String>(search_id);
            d.remove::<bool>(id.with("focused"));
        });
    } else {
        ctx.data_mut(|d| {
            d.insert_temp(search_id, search);
            d.get_temp_mut_or_default::<Vec<PathBuf>>(wanted_id())
                .extend(wanted);
        });
    }
    if tiles {
        ctx.data_mut(|d| d.insert_persisted(grid_id, grid));
    }
    picked
}

/// The thumbnail of a choice's file, the Project panel's own, or its icon. A part of a file (a
/// model's mesh or material, a sprite sheet's frame) shows its file's, as the Project panel
/// does; a model's embedded image, which its render isn't, shows its kind's icon. Every
/// thumbnail shown is asked for each frame, so one remade there (a material changed) is the
/// one shown here too.
fn picture(
    ui: &Ui,
    rect: Rect,
    c: &Choice,
    icon: &str,
    thumbs: Option<&Thumbs>,
    wanted: &mut Vec<PathBuf>,
) {
    let t = Tokens::get(ui.ctx());
    if c.value.is_empty() {
        icons::paint(ui, rect, "circle-x", rect.height() * 0.6, t.text_faint);
        return;
    }
    if let Some(own) = c.icon {
        icons::paint(ui, rect, own, rect.height() * 0.8, t.icon);
        return;
    }
    let embedded_image = c.value.contains("#t");
    let file = c.path.as_ref().filter(|_| !embedded_image);
    if let Some(p) = file
        && crate::project_browser::has_thumbnail(umbara_assets::AssetKind::of(p))
    {
        // Asked for only while it shows (the chooser lists every asset of its kind).
        if ui.is_rect_visible(rect) {
            wanted.push(p.clone());
        }
        if let Some(&(tex, disc)) = thumbs.and_then(|m| m.get(p)) {
            if disc {
                let r = crate::preview::thumbnail_disc() * rect.height() * 0.5;
                crate::preview::paint_disc(ui.painter(), tex, rect, rect.center(), r);
            } else {
                egui::Image::new((tex, rect.size()))
                    .corner_radius(3.0)
                    .paint_at(ui, rect);
            }
            return;
        }
    }
    let (name, color) = match &c.path {
        Some(p) => crate::project_browser::file_icon(&p.to_string_lossy(), &t),
        None => (icon, t.icon),
    };
    let name = if c.value.starts_with("builtin:") || embedded_image {
        icon
    } else {
        name
    };
    icons::paint(ui, rect, name, rect.height() * 0.8, color);
}

/// Hovered: the full name and its folder.
fn tooltip(resp: egui::Response, c: &Choice) -> egui::Response {
    let folder = c
        .path
        .as_ref()
        .and_then(|p| p.parent())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .filter(|p| !p.is_empty());
    match folder {
        Some(f) => resp.on_hover_text(format!("{}\n{f}", c.name)),
        None => resp.on_hover_text(&c.name),
    }
}

fn tile(
    ui: &mut Ui,
    c: &Choice,
    current: &str,
    icon: &str,
    thumbs: Option<&Thumbs>,
    wanted: &mut Vec<PathBuf>,
) -> bool {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(TILE, Sense::click());
    let selected = c.value == current;
    if selected {
        ui.painter()
            .rect_filled(rect.shrink(2.0), t.radius, t.row_selected);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect.shrink(2.0), t.radius, t.hover.gamma_multiply(0.6));
    }
    let pic = Rect::from_center_size(pos2(rect.center().x, rect.top() + 34.0), vec2(52.0, 52.0));
    picture(ui, pic, c, icon, thumbs, wanted);
    let text = Rect::from_min_max(
        pos2(rect.left() + 4.0, rect.top() + 64.0),
        pos2(rect.right() - 4.0, rect.bottom() - 2.0),
    );
    let galley = ui.painter().layout(
        c.name.clone(),
        egui::FontId::proportional(11.5),
        if selected { t.text } else { t.text_dim },
        text.width(),
    );
    ui.painter().with_clip_rect(text).galley(
        pos2(text.center().x - galley.size().x * 0.5, text.top()),
        galley,
        Color32::WHITE,
    );
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, &c.name)
    });
    tooltip(resp, c).clicked()
}

fn list_row(
    ui: &mut Ui,
    c: &Choice,
    current: &str,
    icon: &str,
    thumbs: Option<&Thumbs>,
    wanted: &mut Vec<PathBuf>,
) -> bool {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let selected = c.value == current;
    if selected {
        ui.painter().rect_filled(rect, t.radius_sm, t.row_selected);
    } else if resp.hovered() {
        ui.painter()
            .rect_filled(rect, t.radius_sm, t.hover.gamma_multiply(0.6));
    }
    let pic = Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(18.0, 18.0));
    picture(ui, pic, c, icon, thumbs, wanted);
    ui.painter().text(
        pos2(rect.left() + 30.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        &c.name,
        egui::FontId::proportional(12.5),
        t.text,
    );
    if let Some(folder) = c.path.as_ref().and_then(|p| p.parent()) {
        ui.painter().text(
            pos2(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            folder.to_string_lossy().replace('\\', "/"),
            egui::FontId::proportional(11.0),
            t.text_faint,
        );
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, &c.name)
    });
    tooltip(resp, c).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every word typed must be in the name or the folder, in any case.
    #[test]
    fn the_search_looks_at_names_and_folders() {
        let c = Choice {
            value: "g".into(),
            name: "Rock Albedo".into(),
            path: Some(PathBuf::from("Textures/Nature/rock_albedo.png")),
            icon: None,
        };
        assert!(matches("", &c));
        assert!(matches("rock", &c));
        assert!(matches("ALBEDO nature", &c));
        assert!(!matches("rock metal", &c));
        let none = Choice {
            value: String::new(),
            name: "None".into(),
            path: None,
            icon: None,
        };
        assert!(matches("no", &none));
    }
}
