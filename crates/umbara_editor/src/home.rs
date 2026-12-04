//! The start page, shown until a project is open: open or create a project, or pick one of
//! the recent ones.

use std::path::{Path, PathBuf};

use egui::{Align2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use crate::icons;
use crate::project::PROJECT_FILE;
use crate::theme::{self, Tokens};

pub enum Action {
    Open(PathBuf),
    /// Remove the recent project at this index from the list.
    Forget(usize),
    PickExisting,
    Create,
}

/// `notice`: what's waiting for a project (a package the editor was opened with).
pub fn ui(
    ui: &mut Ui,
    recent: &[PathBuf],
    gpu: &str,
    error: Option<&str>,
    notice: Option<&str>,
) -> Option<Action> {
    let t = Tokens::get(ui.ctx());
    let mut action = None;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(640.0);
                ui.add_space((ui.available_height() * 0.10).max(32.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    ui.add(
                        egui::Image::new(egui::include_image!("../assets/app-icon/umbara.svg"))
                            .fit_to_exact_size(vec2(40.0, 40.0)),
                    );
                    ui.label(RichText::new("Umbara").font(theme::semibold(30.0)));
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .color(t.text_dim),
                    );
                    ui.label(RichText::new("·").color(t.text_faint));
                    ui.label(RichText::new(gpu).color(t.text_dim));
                });
                ui.add_space(26.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let w = (ui.available_width() - 12.0) / 2.0;
                    if action_card(ui, w, "folder-open", "Open", "An existing Umbara project")
                        .clicked()
                    {
                        action = Some(Action::PickExisting);
                    }
                    if action_card(
                        ui,
                        w,
                        "folder-plus",
                        "Create",
                        "A new project in a new folder",
                    )
                    .clicked()
                    {
                        action = Some(Action::Create);
                    }
                });

                if let Some(err) = error {
                    ui.add_space(12.0);
                    ui.colored_label(t.danger, err);
                }
                if let Some(n) = notice {
                    ui.add_space(12.0);
                    ui.colored_label(t.accent, n);
                }

                ui.add_space(30.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.label(
                        RichText::new("RECENT PROJECTS")
                            .font(theme::semibold(10.5))
                            .color(t.text_faint),
                    );
                    ui.add_space(4.0);
                    if recent.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Projects you open or create will be listed here.")
                                .color(t.text_faint),
                        );
                    }
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (i, path) in recent.iter().enumerate() {
                        match recent_row(ui, path) {
                            Some(RecentClick::Open) => action = Some(Action::Open(path.clone())),
                            Some(RecentClick::Forget) => action = Some(Action::Forget(i)),
                            None => {}
                        }
                    }
                });
                ui.add_space(24.0);
            });
        });
    action
}

/// A large clickable card.
fn action_card(ui: &mut Ui, width: f32, icon: &str, title: &str, subtitle: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 116.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    let fill = if resp.hovered() { t.hover } else { t.card };
    let stroke = if resp.hovered() {
        t.accent
    } else {
        t.field_border
    };
    let p = ui.painter();
    p.rect(
        rect,
        t.radius_lg,
        fill,
        Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    icons::paint(
        ui,
        Rect::from_center_size(pos2(rect.center().x, rect.top() + 34.0), vec2(28.0, 28.0)),
        icon,
        26.0,
        t.accent,
    );
    p.text(
        pos2(rect.center().x, rect.top() + 68.0),
        Align2::CENTER_CENTER,
        title,
        theme::semibold(14.0),
        t.text,
    );
    p.text(
        pos2(rect.center().x, rect.top() + 90.0),
        Align2::CENTER_CENTER,
        subtitle,
        egui::FontId::proportional(11.5),
        t.text_dim,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

enum RecentClick {
    Open,
    Forget,
}

/// A recent project: its folder's name and path, and a button to drop it from the list. One
/// whose folder is gone says so.
fn recent_row(ui: &mut Ui, path: &Path) -> Option<RecentClick> {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(rect, t.radius, t.hover);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let missing = !path.join(PROJECT_FILE).is_file();
    let y = rect.center().y;
    // The game's icon (Build Settings), or a folder.
    match (!missing).then(|| project_icon(ui.ctx(), path)).flatten() {
        Some(tex) => {
            let r = Rect::from_center_size(pos2(rect.left() + 20.0, y), vec2(26.0, 26.0));
            egui::Image::new((tex.id(), r.size()))
                .corner_radius(4)
                .paint_at(ui, r);
        }
        None => icons::paint(
            ui,
            Rect::from_center_size(pos2(rect.left() + 20.0, y), vec2(18.0, 18.0)),
            "folder",
            16.0,
            if missing { t.text_faint } else { t.icon },
        ),
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    // Leave room for the remove button; long paths are cut at the row's edge.
    let p = ui.painter_at(rect.with_max_x(rect.right() - 36.0));
    let name_rect = p.text(
        pos2(rect.left() + 40.0, y - 8.0),
        Align2::LEFT_CENTER,
        name,
        theme::medium(12.5),
        if missing { t.text_dim } else { t.text },
    );
    if missing {
        p.text(
            pos2(name_rect.right() + 8.0, y - 8.0),
            Align2::LEFT_CENTER,
            "Not found",
            egui::FontId::proportional(11.0),
            t.danger,
        );
    }
    p.text(
        pos2(rect.left() + 40.0, y + 8.0),
        Align2::LEFT_CENTER,
        path.display().to_string(),
        egui::FontId::proportional(11.0),
        t.text_faint,
    );
    let mut forget = false;
    if hovered || ui.rect_contains_pointer(rect) {
        let x_rect = Rect::from_center_size(pos2(rect.right() - 18.0, y), vec2(20.0, 20.0));
        let x = ui
            .interact(x_rect, resp.id.with("forget"), Sense::click())
            .on_hover_text("Remove from list");
        if x.hovered() {
            ui.painter().rect_filled(x_rect, t.radius_sm, t.pressed);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        icons::paint(ui, x_rect, "x", 12.0, t.text_faint);
        forget = x.clicked();
    }
    if forget {
        Some(RecentClick::Forget)
    } else if resp.clicked() {
        Some(RecentClick::Open)
    } else {
        None
    }
}

/// A project's game icon (Build Settings > Icon), read once per change of its `umbara.toml`
/// and kept as a small texture; `None` without one.
fn project_icon(ctx: &egui::Context, root: &Path) -> Option<egui::TextureHandle> {
    let toml = root.join(PROJECT_FILE);
    let stamp = std::fs::metadata(&toml).and_then(|m| m.modified()).ok();
    let key = egui::Id::new(("project-icon", root));
    type Cached = (Option<std::time::SystemTime>, Option<egui::TextureHandle>);
    if let Some((s, tex)) = ctx.data(|d| d.get_temp::<Cached>(key))
        && s == stamp
    {
        return tex;
    }
    let tex = load_project_icon(ctx, root);
    ctx.data_mut(|d| d.insert_temp::<Cached>(key, (stamp, tex.clone())));
    tex
}

fn load_project_icon(ctx: &egui::Context, root: &Path) -> Option<egui::TextureHandle> {
    let project = crate::project::Project::open(root).ok()?;
    let guid = project.build.icon.trim().to_owned();
    if guid.is_empty() {
        return None;
    }
    let file = find_asset(&project.assets(), &guid)?;
    let img = umbara_assets::import::load_image(&file).ok()?;
    // Small: a row's icon.
    let img = umbara_assets::import::fit_size(img, 64);
    let color = egui::ColorImage::from_rgba_unmultiplied(
        [img.width as usize, img.height as usize],
        &img.rgba,
    );
    Some(ctx.load_texture(
        format!("project-icon:{}", root.display()),
        color,
        egui::TextureOptions::LINEAR,
    ))
}

/// The file whose `.meta` holds `guid`, under `dir`.
fn find_asset(dir: &Path, guid: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_asset(&path, guid) {
                return Some(found);
            }
        } else if path.extension().is_some_and(|e| e == "meta")
            && std::fs::read_to_string(&path).is_ok_and(|t| t.contains(guid))
        {
            return Some(path.with_extension(""));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_show_their_game_icon() {
        let parent = std::env::temp_dir().join(format!("umbara-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        let _ = std::fs::create_dir_all(&parent);
        let Ok(mut p) = crate::project::Project::create(&parent, "Iconic") else {
            unreachable!("created");
        };
        let ctx = egui::Context::default();
        assert!(project_icon(&ctx, &p.root).is_none(), "no icon: the folder");
        let img = umbara_assets::ImageData {
            width: 128,
            height: 128,
            rgba: vec![200; 128 * 128 * 4],
            bc: None,
            hdr: Vec::new(),
        };
        let png = umbara_assets::pak::encode_png(&img).unwrap_or_default();
        let Ok(guid) = umbara_assets::write_new_asset(&p.assets().join("Textures/Icon.png"), "")
        else {
            unreachable!("written");
        };
        let _ = std::fs::write(p.assets().join("Textures/Icon.png"), png);
        p.build.icon = guid;
        let _ = p.save_build_settings();
        let Some(tex) = project_icon(&ctx, &p.root) else {
            unreachable!("the icon is found");
        };
        assert_eq!(tex.size(), [64, 64], "kept small");
        let _ = std::fs::remove_dir_all(&parent);
    }
}
