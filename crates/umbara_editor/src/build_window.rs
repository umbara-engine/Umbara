//! File > Build Settings: which platform, the game's name, the scene it starts in, its window
//! and where the build goes. The settings are the project's (`umbara.toml`); building itself
//! is [`umbara_runtime::export`].

use std::path::{Path, PathBuf};

use egui::{Align, Layout, RichText, vec2};
use umbara_assets::{AssetDb, AssetKind};
use umbara_runtime::export::{self, Platform};

use crate::project::Project;
use crate::theme::{self, Tokens};
use crate::widgets;

#[derive(Default)]
pub struct BuildWindow {
    pub open: bool,
    /// What the last build said: where it went, or what went wrong.
    pub last: Option<Result<(String, PathBuf), String>>,
}

pub enum Request {
    Build {
        run: bool,
    },
    /// Stop the build in progress.
    Cancel,
    Reveal(PathBuf),
}

/// What a build of a project needs, as its settings say: the game's name, its manifest, the
/// player to copy for its platform and where the build goes.
pub struct Plan {
    pub name: String,
    pub manifest: umbara_assets::pak::GameManifest,
    pub platform: Platform,
    pub template: PathBuf,
    pub output: PathBuf,
}

/// The project's settings, as the text that goes in the game.
pub struct Settings {
    pub input: String,
    pub graphics: String,
    pub physics: String,
}

/// The build `project`'s settings ask for. The game starts in the first of Scenes In Build,
/// else the main scene setting, else `open_scene`.
pub fn plan(
    project: &Project,
    settings: Settings,
    open_scene: Option<String>,
) -> Result<Plan, String> {
    let build = &project.build;
    let main_scene = match build.scenes.first() {
        Some(first) => first.clone(),
        None if !build.main_scene.is_empty() => build.main_scene.clone(),
        None => open_scene.ok_or("Save the open scene, or add scenes to Scenes In Build")?,
    };
    let platform = build.platform;
    let template = export::find_template(platform, &export::editor_dir())
        .ok_or_else(|| format!("There is no player for {} here", platform.label()))?;
    let name = if build.name.trim().is_empty() {
        project.name.clone()
    } else {
        build.name.trim().to_owned()
    };
    let manifest = umbara_assets::pak::GameManifest {
        name: name.clone(),
        main_scene,
        scenes: build.scenes.clone(),
        window: build.window.clone(),
        input: settings.input,
        layers: project.tags_and_layers.layers.clone(),
        version: build.version.clone(),
        company: build.company.clone(),
        icon: build.icon.clone(),
        graphics: settings.graphics,
        physics: settings.physics,
        ..Default::default()
    };
    Ok(Plan {
        name,
        manifest,
        platform,
        template,
        output: output_dir(project),
    })
}

/// Where builds for `platform` go: the setting, or `Builds/<platform>`.
pub fn output_dir(project: &Project) -> PathBuf {
    let out = project.build.output.trim();
    if out.is_empty() {
        project.builds().join(project.build.platform.label())
    } else {
        project.root.join(out)
    }
}

impl BuildWindow {
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        project: &mut Project,
        db: &AssetDb,
        open_scene: Option<&str>,
        building: Option<(usize, usize)>,
    ) -> Option<Request> {
        if !self.open {
            return None;
        }
        let t = Tokens::get(ctx);
        let mut request = None;
        let mut changed = false;
        let mut open = true;
        let editor_dir = export::editor_dir();
        let out = output_dir(project);
        let root = project.root.clone();
        let project_name = project.name.clone();
        egui::Window::new("Build Settings")
            // In the middle of the editor, not over its panels' corner.
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.set_width(520.0);
                let b = &mut project.build;
                ui.label(RichText::new("Platform").font(theme::semibold(13.0)));
                ui.add_space(2.0);
                for p in Platform::ALL {
                    let found = export::find_template(p, &editor_dir);
                    ui.horizontal(|ui| {
                        if ui.radio(b.platform == p, p.label()).clicked() && b.platform != p {
                            b.platform = p;
                            changed = true;
                        }
                        let (text, color) = if found.is_some() {
                            ("player ready", t.success)
                        } else {
                            ("no player yet", t.text_faint)
                        };
                        ui.label(RichText::new(text).size(11.5).color(color));
                    });
                }
                if export::find_template(b.platform, &editor_dir).is_none() {
                    ui.add_space(4.0);
                    let how = if b.platform == Platform::Web {
                        format!(
                            "Umbara has no web player here. Build it with \
                             scripts/build-web.ps1 (it goes to target/templates/web), or put \
                             it in templates/web/ beside the editor ({}).",
                            editor_dir.display()
                        )
                    } else {
                        format!(
                            "Umbara has no player for {} here. Build one on {0} with \
                             `cargo build --release -p umbara_player` and put it in \
                             templates/{}/ beside the editor ({}).",
                            b.platform.label(),
                            b.platform.folder(),
                            editor_dir.display()
                        )
                    };
                    ui.label(RichText::new(how).size(11.5).color(t.warning));
                }
                if b.platform == Platform::Web {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "Web games run in browsers with WebGPU (Chrome, Edge, Safari, \
                             Firefox). Put the folder on any web server; Build And Run serves \
                             it on this computer and opens the browser.",
                        )
                        .size(11.5)
                        .color(t.text_faint),
                    );
                }
                ui.add_space(10.0);
                egui::Grid::new("build-grid")
                    .num_columns(2)
                    .spacing(vec2(12.0, 8.0))
                    .show(ui, |ui| {
                        ui.label("Game name");
                        changed |= ui
                            .add(
                                widgets::text_field(&mut b.name)
                                    .hint_text(&project_name)
                                    .desired_width(330.0),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Scenes In Build");
                        let scenes: Vec<(String, String)> = db
                            .of_kind(AssetKind::Scene)
                            .map(|a| (a.guid.clone(), a.name()))
                            .collect();
                        let name_of = |guid: &str| {
                            scenes
                                .iter()
                                .find(|(g, _)| g == guid)
                                .map_or_else(|| "Missing scene".to_owned(), |(_, n)| n.clone())
                        };
                        ui.vertical(|ui| {
                            ui.set_width(330.0);
                            if b.scenes.is_empty() {
                                let open_name = open_scene.map(name_of);
                                ui.label(
                                    RichText::new(match open_name {
                                        Some(n) => {
                                            format!("None: the game starts in the open scene ({n})")
                                        }
                                        None => {
                                            "None: the game starts in the open scene".to_owned()
                                        }
                                    })
                                    .size(11.5)
                                    .color(t.text_faint),
                                );
                            }
                            let names: Vec<String> = b.scenes.iter().map(|g| name_of(g)).collect();
                            if let Some(edit) = scene_list(ui, &names) {
                                match edit {
                                    ListEdit::Move(from, to) => {
                                        let g = b.scenes.remove(from);
                                        b.scenes.insert(to.min(b.scenes.len()), g);
                                    }
                                    ListEdit::Remove(i) => {
                                        b.scenes.remove(i);
                                    }
                                }
                                changed = true;
                            }
                            ui.horizontal(|ui| {
                                if let Some(open) = open_scene
                                    && !b.scenes.iter().any(|g| g == open)
                                    && ui.button("Add Open Scene").clicked()
                                {
                                    b.scenes.push(open.to_owned());
                                    changed = true;
                                }
                                let missing: Vec<&(String, String)> = scenes
                                    .iter()
                                    .filter(|(g, _)| !b.scenes.contains(g))
                                    .collect();
                                if !missing.is_empty() {
                                    ui.menu_button("Add Scene", |ui| {
                                        for (g, name) in missing {
                                            if ui.button(name).clicked() {
                                                b.scenes.push(g.clone());
                                                changed = true;
                                            }
                                        }
                                    });
                                }
                            });
                        });
                        ui.end_row();

                        ui.label("Version");
                        ui.horizontal(|ui| {
                            changed |= ui
                                .add(
                                    widgets::text_field(&mut b.version)
                                        .hint_text("1.0.0")
                                        .desired_width(110.0),
                                )
                                .changed();
                            ui.label("Company");
                            changed |= ui
                                .add(widgets::text_field(&mut b.company).desired_width(150.0))
                                .changed();
                        });
                        ui.end_row();

                        ui.label("Icon");
                        ui.horizontal(|ui| {
                            let textures: Vec<(String, String)> = db
                                .of_kind(AssetKind::Texture)
                                .map(|a| (a.guid.clone(), a.name()))
                                .collect();
                            let shown = textures
                                .iter()
                                .find(|(g, _)| *g == b.icon)
                                .map_or_else(|| "Default".to_owned(), |(_, n)| n.clone());
                            widgets::combo("build-icon")
                                .selected_text(shown)
                                .width(220.0)
                                .show_ui(ui, |ui| {
                                    if ui.selectable_label(b.icon.is_empty(), "Default").clicked() {
                                        b.icon.clear();
                                        changed = true;
                                    }
                                    for (g, n) in &textures {
                                        if ui.selectable_label(b.icon == *g, n).clicked() {
                                            b.icon.clone_from(g);
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label(
                                RichText::new("A square image, 256 px or more")
                                    .size(11.0)
                                    .color(t.text_faint),
                            );
                        });
                        ui.end_row();

                        ui.label("Window");
                        ui.horizontal(|ui| {
                            let w = &mut b.window;
                            ui.add_space(0.0);
                            changed |= crate::number::number(
                                ui,
                                &mut w.width,
                                crate::number::NumberOpts {
                                    speed: 1.0,
                                    range: Some((64.0, 7680.0)),
                                    width: Some(80.0),
                                    ..Default::default()
                                },
                            )
                            .changed();
                            ui.label("×");
                            ui.add_space(0.0);
                            changed |= crate::number::number(
                                ui,
                                &mut w.height,
                                crate::number::NumberOpts {
                                    speed: 1.0,
                                    range: Some((64.0, 4320.0)),
                                    width: Some(80.0),
                                    ..Default::default()
                                },
                            )
                            .changed();
                            changed |= ui.checkbox(&mut w.fullscreen, "Fullscreen").changed();
                            changed |= ui.checkbox(&mut w.resizable, "Resizable").changed();
                        });
                        ui.end_row();

                        ui.label("Splash Screen");
                        changed |= ui
                            .checkbox(&mut b.window.splash, "Show the engine's splash at start")
                            .on_hover_text(
                                "A few seconds on black before the game, while its first scene loads: the engine's crescent comes closer and rushes past, then \"Made with Umbara\"",
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Output");
                        ui.horizontal(|ui| {
                            ui.set_max_width(330.0);
                            // The folder's end is what tells builds apart: the start is cut
                            // instead (all of it in the tooltip).
                            let full = out.display().to_string();
                            ui.add(
                                egui::Label::new(
                                    RichText::new(shorten_start(&full, 52)).color(t.text_dim),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&full);
                        });
                        ui.end_row();
                        ui.label("");
                        ui.horizontal(|ui| {
                            if ui.button("Browse…").clicked()
                                && let Some(dir) =
                                    rfd::FileDialog::new().set_directory(&out).pick_folder()
                            {
                                b.output = relative(&dir, &root);
                                changed = true;
                            }
                            if !b.output.is_empty() && ui.button("Default").clicked() {
                                b.output.clear();
                                changed = true;
                            }
                        });
                        ui.end_row();
                    });

                if let Some((done, total)) = building {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let f = if total == 0 {
                            0.0
                        } else {
                            done as f32 / total as f32
                        };
                        ui.add(
                            egui::ProgressBar::new(f)
                                .text(format!("Cooking assets: {done} of {total}"))
                                .desired_width(ui.available_width() - 80.0),
                        );
                        if ui.button("Cancel").clicked() {
                            request = Some(Request::Cancel);
                        }
                    });
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                }
                if let Some(last) = &self.last {
                    ui.add_space(8.0);
                    match last {
                        Ok((text, dir)) => {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(text).color(t.success));
                                if ui.small_button("Show").clicked() {
                                    request = Some(Request::Reveal(dir.clone()));
                                }
                            });
                        }
                        Err(e) => {
                            ui.label(RichText::new(e).color(t.danger));
                        }
                    }
                }
                ui.add_space(12.0);
                ui.add_enabled_ui(building.is_none(), |ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_run = b.platform.runs_here();
                        if ui
                            .add_enabled(
                                can_run,
                                egui::Button::new(
                                    RichText::new("Build And Run").color(t.accent_text),
                                )
                                .fill(t.accent)
                                .min_size(vec2(110.0, 26.0)),
                            )
                            .on_disabled_hover_text("Games for other platforms run there")
                            .clicked()
                        {
                            request = Some(Request::Build { run: true });
                        }
                        if ui
                            .add(egui::Button::new("Build").min_size(vec2(90.0, 26.0)))
                            .clicked()
                        {
                            request = Some(Request::Build { run: false });
                        }
                    });
                });
            });
        crate::widgets::close_hover(ctx, crate::widgets::window_id("Build Settings"));
        self.open = open;
        if changed {
            let _ = project.save_build_settings();
        }
        request
    }
}

/// `dir` relative to `root` when inside it, else as it is.
/// A build in progress, as the window over the editor shows it.
pub struct Building<'a> {
    pub name: &'a str,
    pub progress: &'a export::Progress,
}

/// The window over everything while the game builds: what's being built, a bar of how far
/// along it is (the assets cooked, then the files written) and Cancel. It can't be closed or
/// clicked past: the build ends it. Returns whether Cancel was pressed.
pub fn progress_modal(ctx: &egui::Context, b: &Building) -> bool {
    use std::sync::atomic::Ordering;
    let t = Tokens::get(ctx);
    let (done, total) = b.progress.get();
    let cancelling = b.progress.cancel.load(Ordering::Relaxed);
    let detail = if cancelling {
        "Cancelling…".to_owned()
    } else {
        match b.progress.stage() {
            export::Stage::Preparing => "Finding what the game uses".to_owned(),
            export::Stage::Cooking => format!("Cooking assets: {done} of {total}"),
            export::Stage::Writing => "Writing the game's files".to_owned(),
        }
    };
    let fraction = b.progress.fraction();
    let mut cancel = false;
    // Closing it (Escape, a click outside) does nothing: only the build's end does.
    let _ = egui::Modal::new(egui::Id::new("build-progress"))
        .frame(theme::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(RichText::new(format!("Building {}", b.name)).font(theme::semibold(14.0)));
            ui.add_space(12.0);
            ui.add(
                egui::ProgressBar::new(fraction)
                    .desired_width(ui.available_width())
                    .desired_height(8.0)
                    .fill(t.accent),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(detail).size(11.5).color(t.text_faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{:.0} %", fraction * 100.0))
                            .size(11.5)
                            .color(t.text_faint),
                    );
                });
            });
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                cancel = ui
                    .add_enabled(!cancelling, egui::Button::new("Cancel"))
                    .clicked();
            });
        });
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
    cancel
}

fn relative(dir: &Path, root: &Path) -> String {
    dir.strip_prefix(root)
        .unwrap_or(dir)
        .display()
        .to_string()
        .replace('\\', "/")
}

/// What was done to the scenes in the build.
enum ListEdit {
    /// One dragged from its place to another.
    Move(usize, usize),
    Remove(usize),
}

/// The scenes in the build, in order (the first starts the game): each row dragged by its
/// handle to another place, its red cross taking it out; a right-click offers the same.
fn scene_list(ui: &mut egui::Ui, names: &[String]) -> Option<ListEdit> {
    let t = Tokens::get(ui.ctx());
    const ROW: f32 = 24.0;
    let drag_id = egui::Id::new("build-scenes-drag");
    let mut dragging: Option<usize> = ui.data(|d| d.get_temp(drag_id));
    let mut edit = None;
    let mut rows = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(
            vec2(ui.available_width(), ROW),
            egui::Sense::click_and_drag(),
        );
        rows.push(rect);
        if resp.drag_started() {
            dragging = Some(i);
        }
        let lifted = dragging == Some(i);
        if resp.hovered() || lifted {
            ui.painter().rect_filled(rect, t.radius_sm, t.hover);
        }
        // The handle: two columns of dots.
        for (col, row) in (0..2).flat_map(|c| (0..3).map(move |r| (c, r))) {
            ui.painter().circle_filled(
                egui::pos2(
                    rect.left() + 8.0 + col as f32 * 4.0,
                    rect.center().y - 4.0 + row as f32 * 4.0,
                ),
                1.1,
                t.text_faint,
            );
        }
        ui.painter().text(
            egui::pos2(rect.left() + 22.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            i.to_string(),
            egui::FontId::monospace(11.5),
            t.text_faint,
        );
        let shown = if i == 0 {
            format!("{name}  (starts here)")
        } else {
            name.clone()
        };
        ui.painter()
            .with_clip_rect(rect.shrink2(vec2(0.0, 0.0)).with_max_x(rect.right() - 26.0))
            .text(
                egui::pos2(rect.left() + 40.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                shown,
                egui::FontId::proportional(12.5),
                t.text,
            );
        let resp = resp.on_hover_text("Drag to change the order (the first starts the game)");
        let x = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 13.0, rect.center().y),
            vec2(20.0, 20.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(x));
        if crate::icons::remove_button(&mut child, "Leave it out of the build").clicked() {
            edit = Some(ListEdit::Remove(i));
        }
        resp.context_menu(|ui| {
            if ui
                .add_enabled(i > 0, egui::Button::new("Move Up"))
                .clicked()
            {
                edit = Some(ListEdit::Move(i, i - 1));
            }
            if ui
                .add_enabled(i + 1 < names.len(), egui::Button::new("Move Down"))
                .clicked()
            {
                edit = Some(ListEdit::Move(i, i + 1));
            }
            if ui.button("Remove").clicked() {
                edit = Some(ListEdit::Remove(i));
            }
        });
    }
    // Dragged: a line where it would go, moved there when let go.
    if let Some(from) = dragging {
        let pointer = ui.ctx().pointer_interact_pos();
        let to = pointer.map_or(from, |p| {
            rows.iter()
                .position(|r| p.y < r.center().y)
                .unwrap_or(rows.len())
        });
        if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
            let y = if to < rows.len() {
                rows[to].top()
            } else {
                last.bottom()
            };
            ui.painter().hline(
                first.left()..=first.right(),
                y,
                egui::Stroke::new(2.0, t.accent),
            );
        }
        if ui.input(|i| i.pointer.any_released()) {
            // Taken out first: a place below it is one less.
            let to = if to > from { to - 1 } else { to };
            if to != from {
                edit = Some(ListEdit::Move(from, to));
            }
            dragging = None;
        }
    }
    ui.data_mut(|d| match dragging {
        Some(i) => {
            d.insert_temp(drag_id, i);
        }
        None => d.remove::<usize>(drag_id),
    });
    edit
}

/// `text` cut at its start to `max` characters, an ellipsis in front.
fn shorten_start(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_owned();
    }
    let tail: String = text.chars().skip(n - max + 1).collect();
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use std::sync::atomic::Ordering;

    /// The window shows the build's name, its stage and how far along it is, can't be closed,
    /// and its Cancel says so.
    #[test]
    fn the_build_window_shows_its_progress_and_cancels() {
        let progress = export::Progress::default();
        progress.total.store(10, Ordering::Relaxed);
        progress.done.store(3, Ordering::Relaxed);
        progress.stage.store(1, Ordering::Relaxed);
        let mut h = Harness::builder()
            .with_size(vec2(600.0, 300.0))
            .build_ui_state(
                |ui, s: &mut (export::Progress, bool, bool)| {
                    // The editor's fonts first: they're there from the next frame.
                    if !s.2 {
                        theme::install_fonts(ui.ctx(), theme::UiFont::default());
                        s.2 = true;
                        return;
                    }
                    let ctx = ui.ctx().clone();
                    let ctx = &ctx;
                    let b = Building {
                        name: "Demo",
                        progress: &s.0,
                    };
                    if progress_modal(ctx, &b) {
                        s.1 = true;
                    }
                },
                (progress, false, false),
            );
        h.run_steps(2);
        h.run_steps(2);
        assert!(h.query_by_label("Building Demo").is_some());
        assert!(h.query_by_label("Cooking assets: 3 of 10").is_some());
        assert!(h.query_by_label("29 %").is_some() || h.query_by_label("28 %").is_some());
        // Escape doesn't close it (only the build's end does).
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(h.query_by_label("Building Demo").is_some());
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(h.state().1, "cancel asked");
        h.state_mut().0.cancel.store(true, Ordering::Relaxed);
        h.run_steps(2);
        assert!(h.query_by_label("Cancelling…").is_some());
        h.state_mut().0.stage.store(2, Ordering::Relaxed);
        h.state_mut().0.cancel.store(false, Ordering::Relaxed);
        h.run_steps(2);
        assert!(h.query_by_label("Writing the game's files").is_some());
    }
}
