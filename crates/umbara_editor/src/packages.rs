//! Packages in the editor: the Export Package window (files picked from the Project panel,
//! with what they use), the Import Package window (what each file does to the project), and
//! the PKG Manager tab (the packages imported into the project, their versions and files).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use egui::{RichText, Ui, vec2};
use umbara_assets::AssetDb;
use umbara_assets::package::{self, Installed, Manifest, Package, Planned, Status};

use crate::theme::{self, Tokens};

/// What the windows and the tab ask the editor for.
pub enum PkgAction {
    /// A package's files were written into the project: look again, and show it (its name);
    /// take the project settings it carries, when chosen, and open again a scene it wrote
    /// over (`written`: where its files went, under `Assets/`).
    Imported {
        name: String,
        settings: Option<toml::Table>,
        written: Vec<String>,
    },
    /// Show a file (under `Assets/`) in the Project panel.
    Ping(String),
    /// Files were moved to the trash: look again.
    Removed,
    Info(String),
    Error(String),
}

/// A package's icon as a texture (kept while its bytes are the same).
fn icon_texture(ctx: &egui::Context, key: &str, png: &[u8]) -> Option<egui::TextureHandle> {
    type Kept = (u64, egui::TextureHandle);
    let id = egui::Id::new(("package-icon", key));
    let hash = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        png.hash(&mut h);
        h.finish()
    };
    if let Some((h, t)) = ctx.data(|d| d.get_temp::<Kept>(id))
        && h == hash
    {
        return Some(t);
    }
    let img = image::load_from_memory(png).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    let tex = ctx.load_texture(
        format!("package-icon-{key}"),
        color,
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, (hash, tex.clone())));
    Some(tex)
}

/// A square for an icon: the picture, or a package glyph.
fn icon_box(ui: &mut Ui, key: &str, png: Option<&[u8]>, size: f32) {
    let t = Tokens::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    ui.painter().rect_filled(rect, t.radius_sm, t.field);
    match png.and_then(|b| icon_texture(ui.ctx(), key, b)) {
        Some(tex) => {
            egui::Image::new((tex.id(), vec2(size, size)))
                .corner_radius(t.radius_sm)
                .paint_at(ui, rect);
        }
        None => crate::icons::paint(ui, rect.shrink(size * 0.25), "package", size * 0.5, t.icon),
    }
}

fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) {
    crate::inspector::row(ui, label, false, None, |ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(f32::INFINITY),
        );
    });
}

/// The Export Package window.
#[derive(Default)]
pub struct ExportWindow {
    pub open: bool,
    manifest: Manifest,
    icon: Option<Vec<u8>>,
    /// The files picked (paths under `Assets/`).
    picked: BTreeSet<String>,
    /// What the picked files use, added.
    dependencies: bool,
    /// The project's settings ([`crate::project::Project::package_settings`]), and whether
    /// the package carries them (a whole game's).
    project_settings: toml::Table,
    pub with_settings: bool,
    /// The files it'll hold: the picked ones, and what they use.
    files: Vec<String>,
    dirty: bool,
    error: Option<String>,
}

impl ExportWindow {
    /// Opens it on `paths` (files and folders under the project's assets), for the project
    /// whose settings are `project_settings`.
    pub fn start(&mut self, db: &AssetDb, paths: &[PathBuf], project_settings: toml::Table) {
        let picked = package::expand(db.root(), paths);
        self.picked = picked.into_iter().collect();
        self.dependencies = true;
        self.project_settings = project_settings;
        self.with_settings = false;
        self.dirty = true;
        self.error = None;
        if self.manifest.version.is_empty() {
            self.manifest.version = "1.0.0".into();
        }
        if self.manifest.name.is_empty() {
            self.manifest.name = paths
                .first()
                .and_then(|p| p.file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        self.open = true;
    }

    pub fn ui(&mut self, ctx: &egui::Context, db: &AssetDb) -> Option<PkgAction> {
        if !self.open {
            return None;
        }
        // The author named last time.
        if self.manifest.author.is_empty() {
            self.manifest.author = ctx
                .data_mut(|d| d.get_persisted::<String>(egui::Id::new("package-author")))
                .unwrap_or_default();
        }
        if self.dirty {
            let picked: Vec<String> = self.picked.iter().cloned().collect();
            self.files = if self.dependencies {
                package::with_dependencies(db, &picked)
            } else {
                picked
            };
            self.dirty = false;
        }
        let mut open = true;
        let mut action = None;
        egui::Window::new("Export Package")
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(vec2(520.0, 560.0))
            .show(ctx, |ui| {
                action = self.contents(ui, db);
            });
        if !open {
            self.open = false;
        }
        action
    }

    /// Writes the package to `out` (what Export… does once a file is picked); closes the
    /// window when it's written, else says why.
    pub fn export_to(
        &mut self,
        ctx: &egui::Context,
        db: &AssetDb,
        out: &Path,
    ) -> Option<PkgAction> {
        self.manifest.made_with = env!("CARGO_PKG_VERSION").into();
        self.manifest.project = self.with_settings.then(|| self.project_settings.clone());
        match package::export(
            db.root(),
            &self.files,
            &self.manifest,
            self.icon.as_deref(),
            out,
        ) {
            Ok(()) => {
                let author = self.manifest.author.clone();
                ctx.data_mut(|d| d.insert_persisted(egui::Id::new("package-author"), author));
                self.open = false;
                Some(PkgAction::Info(format!(
                    "Exported {} ({} files) to {}",
                    self.manifest.name,
                    self.files.len(),
                    out.display()
                )))
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    fn contents(&mut self, ui: &mut Ui, db: &AssetDb) -> Option<PkgAction> {
        let t = Tokens::get(ui.ctx());
        let mut action = None;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                icon_box(ui, "export", self.icon.as_deref(), 72.0);
                ui.horizontal(|ui| {
                    if ui
                        .small_button("Icon…")
                        .on_hover_text("A picture for it (made 256 px at most)")
                        .clicked()
                        && let Some(p) = rfd::FileDialog::new()
                            .set_title("Package Icon")
                            .add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "bmp", "tga"])
                            .pick_file()
                    {
                        match package::icon_png(&p) {
                            Ok(b) => self.icon = Some(b),
                            Err(e) => self.error = Some(e),
                        }
                    }
                    if self.icon.is_some()
                        && ui.small_button("×").on_hover_text("No icon").clicked()
                    {
                        self.icon = None;
                    }
                });
            });
            ui.vertical(|ui| {
                crate::inspector::set_value_column(ui, Some(ui.max_rect()));
                field(ui, "Name", &mut self.manifest.name, "Forest Pack");
                field(ui, "Author", &mut self.manifest.author, "Who made it");
                field(ui, "Version", &mut self.manifest.version, "1.0.0");
                crate::inspector::row(ui, "Description", false, None, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.manifest.description)
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                });
                crate::inspector::set_value_column(ui, None);
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(count(self.files.len())).font(theme::semibold(12.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(&mut self.with_settings, "With the project's settings")
                    .on_hover_text(
                        "For a whole game: its tags, layers, input actions, graphics and physics \
                         settings and Build Settings, taken by a new project it's imported into",
                    );
                if ui
                    .checkbox(&mut self.dependencies, "With what they use")
                    .on_hover_text(
                        "The materials, textures, meshes and scripts the picked files refer to",
                    )
                    .changed()
                {
                    self.dirty = true;
                }
            });
        });
        let picked = self.picked.clone();
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 40.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for f in &self.files {
                    ui.horizontal(|ui| {
                        let (icon, color) = crate::project_browser::file_icon(f, &t);
                        crate::icons::inline(ui, icon, 14.0, color);
                        let used = !picked.contains(f);
                        let text = RichText::new(f).size(12.0);
                        ui.label(if used { text.color(t.text_dim) } else { text });
                        if used {
                            ui.label(RichText::new("used").size(10.5).color(t.text_faint));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !used
                                && crate::icons::small_button(ui, "x", "Leave it out").clicked()
                            {
                                self.picked.remove(f);
                                self.dirty = true;
                            }
                        });
                    });
                }
            });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(t.danger).size(11.5));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = !self.files.is_empty() && !self.manifest.name.trim().is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new("Export…"))
                    .clicked()
                {
                    let name = format!(
                        "{} {}.{}",
                        self.manifest.name.trim(),
                        self.manifest.version.trim(),
                        package::EXT
                    );
                    if let Some(out) = rfd::FileDialog::new()
                        .set_title("Export Package")
                        .set_file_name(name.trim())
                        .add_filter("Umbara package", &[package::EXT])
                        .save_file()
                    {
                        action = self.export_to(ui.ctx(), db, &out);
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.open = false;
                }
            });
        });
        action
    }
}

/// The Import Package window: a package read, and what each of its files does here.
pub struct ImportWindow {
    source: PathBuf,
    pkg: Package,
    planned: Vec<Planned>,
    chosen: HashSet<String>,
    /// Whether the project settings it carries (if it does) are taken.
    pub settings: bool,
    /// The same package imported before (its version).
    previous: Option<String>,
    error: Option<String>,
    /// Import was clicked with a ticked file replacing the open scene's unsaved changes: asked.
    confirm: bool,
}

impl ImportWindow {
    /// `untouched`: the project holds only what a new one starts with
    /// ([`crate::project::Project::is_untouched`]): a whole game's package then replaces its
    /// scene and settings (the conflicts start ticked) and its project settings are taken.
    pub fn new(
        source: &Path,
        db: &AssetDb,
        project_root: &Path,
        untouched: bool,
    ) -> Result<ImportWindow, String> {
        let pkg = package::read(source)?;
        let planned = package::plan(&pkg, db);
        let chosen = planned
            .iter()
            .filter(|p| match p.status {
                Status::Same => false,
                Status::Conflict => untouched,
                _ => true,
            })
            .map(|p| p.path.clone())
            .collect();
        let previous = package::installed(project_root)
            .into_iter()
            .find(|i| i.manifest.name == pkg.manifest.name)
            .map(|i| i.manifest.version);
        Ok(ImportWindow {
            source: source.to_owned(),
            pkg,
            planned,
            chosen,
            settings: untouched,
            previous,
            error: None,
            confirm: false,
        })
    }

    /// What Import does: the chosen files written, the package noted.
    pub fn import(&mut self, project_root: &Path) -> Option<PkgAction> {
        match package::install(&self.pkg, &self.planned, &self.chosen, project_root) {
            Ok(i) => Some(PkgAction::Imported {
                name: i.manifest.name,
                settings: self.pkg.manifest.project.clone().filter(|_| self.settings),
                written: self
                    .planned
                    .iter()
                    .filter(|p| p.status != Status::Same && self.chosen.contains(&p.path))
                    .map(|p| p.target.clone())
                    .chain(
                        i.rewritten
                            .iter()
                            .filter_map(|r| r.strip_prefix("Assets/").map(str::to_owned)),
                    )
                    .collect(),
            }),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    /// The ticked file that replaces `unsaved` (the open scene, under `Assets/`, when it has
    /// changes not saved): importing it loads the package's in its place.
    fn replaces_unsaved(&self, unsaved: Option<&str>) -> Option<&str> {
        let unsaved = unsaved?;
        self.planned
            .iter()
            .find(|p| {
                p.status != Status::Same
                    && self.chosen.contains(&p.path)
                    && p.target.eq_ignore_ascii_case(unsaved)
            })
            .map(|p| p.target.as_str())
    }

    /// Draws it; `Some` once it's done (imported or cancelled), with what to do. `unsaved`:
    /// the open scene (its path under `Assets/`) when it has changes not saved.
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        project_root: &Path,
        unsaved: Option<&str>,
    ) -> Option<Option<PkgAction>> {
        let mut open = true;
        let mut done = None;
        egui::Window::new("Import Package")
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(vec2(540.0, 560.0))
            .show(ctx, |ui| {
                done = self.contents(ui, project_root, unsaved);
            });
        if !open {
            return Some(None);
        }
        done
    }

    fn contents(
        &mut self,
        ui: &mut Ui,
        project_root: &Path,
        unsaved: Option<&str>,
    ) -> Option<Option<PkgAction>> {
        let t = Tokens::get(ui.ctx());
        let m = &self.pkg.manifest;
        ui.horizontal(|ui| {
            icon_box(
                ui,
                &format!("import-{}", m.name),
                self.pkg.icon.as_deref(),
                72.0,
            );
            ui.vertical(|ui| {
                ui.label(RichText::new(&m.name).font(theme::semibold(16.0)));
                let mut line = format!("Version {}", m.version);
                if !m.author.is_empty() {
                    line.push_str(&format!(" · by {}", m.author));
                }
                ui.label(RichText::new(line).color(t.text_dim));
                made_with(ui, &m.made_with, &t);
                if let Some(prev) = &self.previous {
                    let what = match package::compare_versions(&m.version, prev) {
                        std::cmp::Ordering::Greater => {
                            format!("Updates version {prev}, imported before.")
                        }
                        std::cmp::Ordering::Equal => "Imported before: this version.".to_owned(),
                        std::cmp::Ordering::Less => {
                            format!("Older than version {prev}, imported before.")
                        }
                    };
                    ui.label(RichText::new(what).size(11.5).color(t.warning));
                }
                if !m.description.is_empty() {
                    ui.label(RichText::new(&m.description).size(12.0));
                }
            });
        });
        ui.add_space(6.0);
        if self.pkg.manifest.project.is_some() {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.settings, "");
                crate::icons::inline(ui, "settings", 14.0, t.icon);
                ui.label(RichText::new("Project settings").size(12.0))
                    .on_hover_text(
                        "Its tags and layer names are added, its input actions and graphics and \
                         physics settings used, its Scenes In Build added (with its whole Build \
                         Settings when this project has none)",
                    );
            });
        }
        ui.label(RichText::new(count(self.planned.len())).font(theme::semibold(12.0)));
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 40.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for p in &self.planned {
                    ui.horizontal(|ui| {
                        let can = p.status != Status::Same;
                        let mut on = self.chosen.contains(&p.path);
                        if ui
                            .add_enabled(can, egui::Checkbox::without_text(&mut on))
                            .changed()
                        {
                            if on {
                                self.chosen.insert(p.path.clone());
                            } else {
                                self.chosen.remove(&p.path);
                            }
                        }
                        let (icon, color) = crate::project_browser::file_icon(&p.path, &t);
                        crate::icons::inline(ui, icon, 14.0, color);
                        ui.label(RichText::new(&p.path).size(12.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (text, color, tip) = match &p.status {
                                Status::New => {
                                    ("New", t.accent, "Not in the project: added".to_owned())
                                }
                                Status::Same => {
                                    ("Same", t.text_faint, "Already there, the same".to_owned())
                                }
                                Status::Changed => (
                                    "Replaces",
                                    t.warning,
                                    "There, different: replaced".to_owned(),
                                ),
                                Status::Moved(at) => (
                                    "Replaces",
                                    t.warning,
                                    format!("The same asset, moved to {at}: replaced there"),
                                ),
                                Status::Conflict => (
                                    "Conflict",
                                    t.danger,
                                    "Another asset has its path: left alone, or replaced if \
                                     ticked (what used that asset uses this one)"
                                        .to_owned(),
                                ),
                            };
                            ui.label(RichText::new(text).size(11.0).color(color))
                                .on_hover_text(tip);
                        });
                    });
                }
            });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(t.danger).size(11.5));
        }
        let replaces = self.replaces_unsaved(unsaved).map(str::to_owned);
        if replaces.is_none() {
            self.confirm = false;
        }
        if let Some(scene) = &replaces {
            ui.label(
                RichText::new(format!(
                    "{scene} is open with changes not saved: importing replaces it, and they're \
                     lost (untick it to keep them)"
                ))
                .color(t.danger)
                .size(11.5),
            );
        }
        ui.separator();
        let mut out = None;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(
                    self.source
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                )
                .size(11.0)
                .color(t.text_faint),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Replacing unsaved changes is asked once more.
                if self.confirm {
                    if ui.button("Replace Unsaved Changes").clicked()
                        && let Some(done) = self.import(project_root)
                    {
                        out = Some(Some(done));
                    }
                    if ui.button("Back").clicked() {
                        self.confirm = false;
                    }
                    return;
                }
                if ui.button("Import").clicked() {
                    if replaces.is_some() {
                        self.confirm = true;
                    } else if let Some(done) = self.import(project_root) {
                        out = Some(Some(done));
                    }
                }
                if ui.button("Cancel").clicked() {
                    out = Some(None);
                }
            });
        });
        out
    }
}

/// The PKG Manager tab: the packages imported into the project.
#[derive(Default)]
pub struct PackageManager {
    list: Vec<Installed>,
    /// Which one is shown, by name.
    pub selected: Option<String>,
    read: Option<std::time::Instant>,
    /// Remove's question, open (its name).
    confirm: Option<String>,
}

/// What the tab's toolbar asks for.
pub enum ManagerRequest {
    Import,
    Export,
}

impl PackageManager {
    /// Reads the list again at the next frame.
    pub fn reload(&mut self) {
        self.read = None;
    }

    /// `selected`: how many files and folders the Project panel has selected (what Export
    /// takes).
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        db: &AssetDb,
        project_root: &Path,
        selected: usize,
    ) -> (Option<PkgAction>, Option<ManagerRequest>) {
        let t = Tokens::get(ui.ctx());
        if self.read.is_none_or(|r| r.elapsed().as_secs_f32() > 2.0) {
            self.list = package::installed(project_root);
            self.read = Some(std::time::Instant::now());
        }
        let mut forgotten = false;
        let mut action = None;
        let mut request = None;
        // The toolbar, as the Scene view's.
        let (bar, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 36.0), egui::Sense::hover());
        ui.painter().rect_filled(bar, 0.0, t.panel);
        ui.painter().hline(
            bar.x_range(),
            bar.bottom() - 0.5,
            egui::Stroke::new(1.0, t.separator),
        );
        let mut tools = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bar.shrink2(vec2(8.0, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        tools.spacing_mut().item_spacing.x = 2.0;
        if crate::widgets::icon_text_button(
            &mut tools,
            "download",
            "Import",
            "Import a package (.umbarapkg) into the project",
        )
        .clicked()
        {
            request = Some(ManagerRequest::Import);
        }
        let export_tip = match selected {
            0 => "Export a package: pick the files for it in the Project panel".to_owned(),
            1 => "Export the file or folder selected in the Project panel as a package".to_owned(),
            n => format!(
                "Export the {n} files and folders selected in the Project panel as a package"
            ),
        };
        if crate::widgets::icon_text_button(&mut tools, "upload", "Export", &export_tip).clicked() {
            request = Some(ManagerRequest::Export);
        }
        ui.add_space(4.0);
        if self.list.is_empty() {
            ui.add_space(32.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No packages imported into this project.").color(t.text_dim));
                ui.label(
                    RichText::new("Import a .umbarapkg (Assets > Import Package…), or make one from files in the Project panel (right-click > Export Package…).")
                        .size(11.5)
                        .color(t.text_faint),
                );
            });
            return (action, request);
        }
        if self
            .selected
            .as_ref()
            .is_none_or(|s| !self.list.iter().any(|i| &i.manifest.name == s))
        {
            self.selected = self.list.first().map(|i| i.manifest.name.clone());
        }
        let full = ui.available_rect_before_wrap();
        let list_w = (full.width() * 0.32).clamp(200.0, 320.0);
        let left = egui::Rect::from_min_size(full.min, vec2(list_w, full.height()));
        let right =
            egui::Rect::from_min_max(egui::pos2(full.left() + list_w + 8.0, full.top()), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("pkg-list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for i in &self.list {
                        let on = self.selected.as_deref() == Some(i.manifest.name.as_str());
                        let (rect, resp) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 44.0),
                            egui::Sense::click(),
                        );
                        if on {
                            ui.painter().rect_filled(rect, t.radius_sm, t.row_selected);
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, t.radius_sm, t.hover);
                        }
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(rect.shrink(6.0))
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        let icon = i.icon().and_then(|p| std::fs::read(p).ok());
                        icon_box(&mut child, &i.manifest.name, icon.as_deref(), 32.0);
                        child.vertical(|ui| {
                            ui.label(RichText::new(&i.manifest.name).font(theme::semibold(12.5)));
                            ui.label(
                                RichText::new(&i.manifest.version)
                                    .size(11.0)
                                    .color(t.text_dim),
                            );
                        });
                        if resp.clicked() {
                            self.selected = Some(i.manifest.name.clone());
                        }
                    }
                });
        });
        let Some(i) = self
            .list
            .iter()
            .find(|i| Some(&i.manifest.name) == self.selected.as_ref())
            .cloned()
        else {
            return (action, request);
        };
        ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
            egui::ScrollArea::vertical().id_salt("pkg-details").auto_shrink([false, false]).show(ui, |ui| {
                let m = &i.manifest;
                ui.horizontal(|ui| {
                    let icon = i.icon().and_then(|p| std::fs::read(p).ok());
                    icon_box(ui, &m.name, icon.as_deref(), 64.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&m.name).font(theme::semibold(16.0)));
                        ui.label(RichText::new(format!("Version {}", m.version)).color(t.text_dim));
                        if !m.author.is_empty() {
                            ui.label(RichText::new(format!("By {}", m.author)).color(t.text_dim));
                        }
                        made_with(ui, &m.made_with, &t);
                        ui.label(RichText::new(format!("Imported {}", imported_text(i.imported))).size(11.0).color(t.text_faint));
                    });
                });
                if !m.description.is_empty() {
                    ui.add_space(6.0);
                    ui.label(&m.description);
                }
                ui.add_space(8.0);
                let missing = i.placed.iter().filter(|p| !db.root().join(p).exists()).count();
                let mut head = count(i.placed.len());
                if missing > 0 {
                    head.push_str(&format!(" ({missing} no longer in the project)"));
                }
                ui.label(RichText::new(head).font(theme::semibold(12.0)));
                for p in &i.placed {
                    let here = db.root().join(p).exists();
                    ui.horizontal(|ui| {
                        let (icon, color) = crate::project_browser::file_icon(p, &t);
                        crate::icons::inline(ui, icon, 14.0, if here { color } else { t.text_faint });
                        let text = RichText::new(p).size(12.0);
                        let r = ui.add(egui::Label::new(if here { text } else { text.color(t.text_faint).strikethrough() }).sense(egui::Sense::click()));
                        if here && r.on_hover_text("Show in Project").clicked() {
                            action = Some(PkgAction::Ping(p.clone()));
                        }
                    });
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Forget").on_hover_text("Off this list; its files stay").clicked() {
                        match package::forget(&i) {
                            // The list read again now, not when it's next read.
                            Ok(()) => forgotten = true,
                            Err(e) => action = Some(PkgAction::Error(e)),
                        }
                    }
                    if ui.button("Remove…").on_hover_text("Its files to the system's trash, and off this list").clicked() {
                        self.confirm = Some(m.name.clone());
                    }
                });
                if self.confirm.as_deref() == Some(m.name.as_str()) {
                    ui.add_space(6.0);
                    let here: Vec<&String> = i.placed.iter().filter(|p| db.root().join(p).exists()).collect();
                    ui.label(
                        RichText::new(format!(
                            "Move its {} files in the project to the trash? What uses them loses them.",
                            here.len()
                        ))
                        .color(t.warning),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Move to Trash").clicked() {
                            self.confirm = None;
                            let mut paths = Vec::new();
                            for p in &here {
                                let f = db.root().join(p);
                                let meta = umbara_assets::meta_path(&f);
                                paths.push(f);
                                if meta.exists() {
                                    paths.push(meta);
                                }
                            }
                            action = Some(match trash::delete_all(&paths) {
                                Ok(()) => match package::forget(&i) {
                                    Ok(()) => PkgAction::Removed,
                                    Err(e) => PkgAction::Error(e),
                                },
                                Err(e) => PkgAction::Error(format!("Remove {}: {e}", m.name)),
                            });
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm = None;
                        }
                    });
                }
            });
        });
        if action.is_some() || forgotten {
            self.reload();
        }
        (action, request)
    }
}

/// "1 file", "3 files".
/// The editor version a package was made with (nothing if it doesn't say); a newer one than
/// this editor's with a yellow warning: its assets may use what this one can't read.
fn made_with(ui: &mut Ui, version: &str, t: &Tokens) {
    let version = version.trim();
    if version.is_empty() {
        return;
    }
    let running = env!("CARGO_PKG_VERSION");
    if package::made_with_newer(version, running) {
        ui.horizontal(|ui| {
            crate::icons::inline(ui, "triangle-alert", 14.0, t.warning);
            ui.label(
                RichText::new(format!(
                    "Made with Umbara {version}, newer than this editor ({running})"
                ))
                .size(11.5)
                .color(t.warning),
            )
            .on_hover_text(
                "Some of its assets may use what this version can't read: update Umbara to \
                 import it safely",
            );
        });
    } else {
        ui.label(
            RichText::new(format!("Made with Umbara {version}"))
                .size(11.0)
                .color(t.text_faint),
        );
    }
}

fn count(n: usize) -> String {
    if n == 1 {
        "1 file".to_owned()
    } else {
        format!("{n} files")
    }
}

/// When a package was imported, as a date (UTC).
fn imported_text(secs: u64) -> String {
    if secs == 0 {
        return "—".into();
    }
    // Days since 1970 to a civil date (Howard Hinnant's algorithm).
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    /// A ticked file that replaces the open scene, with changes not saved, is the one
    /// Import asks about; unticked, the same, or no changes: none.
    #[test]
    fn imports_replacing_the_unsaved_scene_are_asked() {
        use super::*;
        let planned = |path: &str, status| Planned {
            path: path.into(),
            target: path.into(),
            status,
        };
        let mut w = ImportWindow {
            source: PathBuf::from("Game.upkg"),
            pkg: Package {
                manifest: Default::default(),
                icon: None,
                entries: Vec::new(),
            },
            planned: vec![
                planned("Scenes/Main.uscene", Status::Changed),
                planned("Scenes/Other.uscene", Status::New),
                planned("Scenes/Same.uscene", Status::Same),
            ],
            chosen: [
                "Scenes/Main.uscene",
                "Scenes/Other.uscene",
                "Scenes/Same.uscene",
            ]
            .map(String::from)
            .into(),
            settings: false,
            previous: None,
            error: None,
            confirm: false,
        };
        assert_eq!(
            w.replaces_unsaved(Some("Scenes/Main.uscene")),
            Some("Scenes/Main.uscene")
        );
        assert_eq!(w.replaces_unsaved(None), None, "saved");
        assert_eq!(w.replaces_unsaved(Some("Scenes/Same.uscene")), None);
        w.chosen.remove("Scenes/Main.uscene");
        assert_eq!(
            w.replaces_unsaved(Some("Scenes/Main.uscene")),
            None,
            "unticked"
        );
    }

    #[test]
    fn import_dates_read_as_days() {
        assert_eq!(super::imported_text(0), "—");
        assert_eq!(super::imported_text(1_764_460_800), "2025-11-30");
        assert_eq!(super::imported_text(951_782_400), "2000-02-29");
    }
}
