//! The Project panel: the folders of `Assets/` as a tree on the left, the open folder's
//! contents as tiles on the right.
//!
//! - Drag files onto a folder to move them (their `.meta` goes along), entities from the
//!   Hierarchy onto a folder to make prefabs, files from the system's file manager to import.
//! - Ctrl-click adds a file to the selection (or takes it out), Shift-click selects the files
//!   from the last one clicked, a box dragged from the space between them selects what it
//!   touches, Ctrl+A every file shown: Export Package takes them all.
//! - F2 renames, Ctrl+D duplicates, Del moves to the trash (when the panel has the focus).
//! - The search box looks through every folder; images show as thumbnails.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{Color32, Rect, RichText, Sense, Ui, pos2, vec2};
use umbara_assets::{AssetKind, meta_path};
use umbara_scene::EntityId;

use crate::hierarchy::EntityDrag;
use crate::icons;
use crate::inspector::PREFAB_BLUE;
use crate::theme::{self, Tokens};
use crate::widgets;

pub enum Action {
    /// Something for the console.
    Info(String),
    Error(String),
    /// A scene was double-clicked.
    OpenScene(PathBuf),
    /// A prefab was double-clicked: edit it.
    OpenPrefab(PathBuf),
    /// An input actions asset was double-clicked.
    OpenInputActions(PathBuf),
    /// A script was double-clicked: open it in the script editor.
    OpenScript(PathBuf),
    /// A shader graph was double-clicked: edit it.
    OpenShaderGraph(PathBuf),
    /// A script was made into a visual script (its file, what to tell): open it.
    Converted(PathBuf, String),
    OpenAnimator(PathBuf),
    /// A prefab's Create Prefab Variant.
    CreateVariant(PathBuf),
    /// A model or prefab's Create Impostor: the Impostor Generator, on it.
    CreateImpostor(PathBuf),
    /// A model was double-clicked: put it in the scene.
    Instantiate(PathBuf),
    /// Entities dropped on a folder: each becomes a prefab there.
    CreatePrefabs {
        dir: PathBuf,
        ids: Vec<EntityId>,
    },
    /// Files were created, moved or deleted: the asset database should look again.
    Changed,
    /// A file or folder was renamed or moved (`from` is now `to`): the asset database should
    /// look again, and what the editor has open there follows it.
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
    /// Find References: what uses the asset (or a folder's assets).
    FindReferences(PathBuf),
    /// Delete was asked for: the editor checks nothing uses it (or asks), then calls
    /// [`ProjectBrowser::delete`].
    Delete(PathBuf),
    /// Export Package: a package of the files (and the folders' files).
    ExportPackage(Vec<PathBuf>),
    /// Import Package: one picked from the disk.
    ImportPackage,
    /// A package (`.umbarapkg`) was double-clicked: shown to be imported.
    OpenPackage(PathBuf),
}

/// An asset being dragged from the Project panel (to the Scene view, the Hierarchy, a folder
/// or an inspector field).
#[derive(Clone, Debug)]
pub struct AssetDrag(pub PathBuf);

/// What a new scene file holds: the default scene.
pub fn new_scene_text() -> String {
    umbara_scene::Scene::default_3d("New Scene")
        .to_ron()
        .unwrap_or_default()
}

struct Item {
    path: PathBuf,
    name: String,
    is_dir: bool,
}

#[derive(Default)]
pub struct ProjectBrowser {
    /// What was selected last time the Inspector looked (to see when it changes).
    pub inspected: Option<PathBuf>,
    /// An item was clicked this frame (even the selected one: the Inspector shows it again).
    clicked: bool,
    /// The folder whose contents are shown; `None` is `Assets/` itself.
    current: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    /// The file or folder selected (the one the Inspector shows).
    selected: Option<PathBuf>,
    /// Every file and folder selected with it (Ctrl, Shift, a box), `selected` among them, in
    /// the order they were picked; empty when it's alone (or once it isn't among them).
    picked: Vec<PathBuf>,
    /// Where a Shift-click's range starts: the last one clicked.
    anchor: Option<PathBuf>,
    /// A box being dragged from the space between the tiles: where it started (from the
    /// grid's corner, so it scrolls with it) and what was selected before it (Ctrl held).
    band: Option<(egui::Vec2, Vec<PathBuf>)>,
    /// Each tile as drawn this frame, for the box.
    tile_rects: Vec<(PathBuf, Rect)>,
    /// The tiles shown, in order (for Shift-clicks).
    order: Vec<PathBuf>,
    /// The current folder's listing, read again after changes and when asked to refresh.
    listing: Option<(PathBuf, Vec<Item>)>,
    /// The folder tree's subfolders, by folder: read once, again when asked to refresh.
    folders: std::collections::HashMap<PathBuf, Vec<PathBuf>>,
    /// Width of the folder tree; 0 until dragged (until then it follows the Hierarchy's).
    tree_w: f32,
    search: String,
    /// Being renamed, and the name typed so far.
    renaming: Option<(PathBuf, String)>,
    /// Shown in the Project panel by another panel, and since when (it flashes).
    pinged: Option<(PathBuf, Instant)>,
    /// Thumbnails the editor made (by file): the texture, and whether it's a sphere to cut
    /// out as a disc (materials).
    pub thumbs: std::collections::HashMap<PathBuf, (egui::TextureId, bool)>,
    /// The files shown this frame that can have a thumbnail (for the editor to make).
    pub wanted: Vec<PathBuf>,
    /// The selection moved by the keyboard: scrolled to next frame.
    scroll_to: bool,
    /// The arrow keys move through the folder tree (it was clicked last), not the files.
    tree_keys: bool,
    /// The folder tree's rows as drawn: folder, depth, whether it has subfolders.
    tree_rows: Vec<(PathBuf, usize, bool)>,
    /// The tree's current folder moved by the keyboard: scrolled to next frame.
    tree_scroll: bool,
}

/// Where the arrow `key` moves the selection in a grid of `len` tiles, `per_row` to a row:
/// left and right one tile, up and down one row; the first tile when nothing is selected.
pub fn grid_step(
    len: usize,
    per_row: usize,
    current: Option<usize>,
    key: egui::Key,
) -> Option<usize> {
    use egui::Key;
    if len == 0 {
        return None;
    }
    let Some(i) = current else {
        return Some(0);
    };
    let per_row = per_row.max(1);
    match key {
        Key::ArrowLeft => i.checked_sub(1),
        Key::ArrowRight => Some(i + 1).filter(|&j| j < len),
        Key::ArrowUp => i.checked_sub(per_row),
        // Down from a row above a shorter last one: its last tile.
        Key::ArrowDown => {
            let row = i / per_row;
            let last_row = (len - 1) / per_row;
            (row < last_row).then(|| (i + per_row).min(len - 1))
        }
        _ => None,
    }
}

/// Whether a file of this kind gets a thumbnail (images, materials, models, prefabs).
pub fn has_thumbnail(kind: AssetKind) -> bool {
    matches!(
        kind,
        AssetKind::Texture | AssetKind::Material | AssetKind::Model | AssetKind::Prefab
    )
}

const TILE: egui::Vec2 = egui::vec2(84.0, 92.0);
const ROW_H: f32 = 22.0;
const FOLDER: Color32 = Color32::from_rgb(214, 178, 96);

/// The icon and its colour for a file, by extension.
pub fn file_icon(name: &str, t: &Tokens) -> (&'static str, Color32) {
    let lower = name.to_lowercase();
    let ext = lower.rsplit_once('.').map_or("", |(_, e)| e);
    let rgb = Color32::from_rgb;
    match ext {
        "luau" | "lua" => ("scroll-text", rgb(96, 160, 240)),
        "uscriptgraph" => ("workflow", rgb(96, 160, 240)),
        "wasm" => ("file-code", rgb(130, 110, 220)),
        "uterrain" => ("mountain", rgb(120, 180, 110)),
        "uscene" => ("clapperboard", rgb(220, 170, 90)),
        "uprefab" => ("package", PREFAB_BLUE),
        "uinput" => ("gamepad-2", rgb(120, 200, 140)),
        "umat" => ("palette", rgb(230, 150, 90)),
        "urt" => ("monitor", rgb(120, 170, 230)),
        "uprobe" => ("globe", rgb(140, 200, 220)),
        "ugraphics" | "uphysics" => ("settings", rgb(170, 170, 185)),
        "upost" => ("sliders-horizontal", rgb(220, 160, 210)),
        "uphysmat" => ("magnet", rgb(120, 200, 150)),
        "uanim" => ("clapperboard", rgb(240, 170, 90)),
        "uanimator" => ("list-tree", rgb(240, 170, 90)),
        "gltf" | "glb" | "obj" | "fbx" | "blend" => ("box", rgb(110, 190, 170)),
        "png" | "jpg" | "jpeg" | "tga" | "bmp" | "gif" | "webp" | "tif" | "tiff" | "qoi"
        | "dds" | "hdr" | "exr" | "ktx2" | "psd" | "psb" | "svg" => ("image", rgb(160, 116, 196)),
        "wav" | "ogg" | "mp3" | "flac" | "aif" | "aiff" | "m4a" => ("music", rgb(230, 120, 140)),
        "usynth" => ("activity", rgb(230, 120, 140)),
        "ttf" | "otf" => ("type", rgb(200, 190, 120)),
        "json" | "csv" => ("file-text", rgb(150, 200, 230)),
        "toml" | "ron" | "yaml" | "yml" => ("file-code", rgb(160, 160, 170)),
        "md" | "txt" => ("file-text", t.text_faint),
        _ => ("file", t.text_faint),
    }
}

fn read_dir(dir: &Path) -> Vec<Item> {
    let mut items: Vec<Item> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    // Hidden files, and the importer's .meta files.
                    if name.starts_with('.') || name.ends_with(".meta") {
                        return None;
                    }
                    let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                    Some(Item {
                        path: entry.path(),
                        name,
                        is_dir,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    items.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    items
}

/// Every file under `dir` whose name contains `query` (any case), for the search box.
fn search(dir: &Path, query: &str) -> Vec<Item> {
    let mut out = Vec::new();
    let q = query.to_lowercase();
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for item in read_dir(&d) {
            if item.is_dir {
                stack.push(item.path.clone());
            }
            if item.name.to_lowercase().contains(&q) {
                out.push(item);
            }
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn subfolders(dir: &Path) -> Vec<PathBuf> {
    read_dir(dir)
        .into_iter()
        .filter(|i| i.is_dir)
        .map(|i| i.path)
        .collect()
}

/// `dir/stem.ext`, or `dir/stem 1.ext`, `dir/stem 2.ext`… whichever doesn't exist yet.
pub fn unique(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let name = |n: usize| {
        let base = if n == 0 {
            stem.to_owned()
        } else {
            format!("{stem} {n}")
        };
        if ext.is_empty() {
            base
        } else {
            format!("{base}.{ext}")
        }
    };
    (0..)
        .map(|n| dir.join(name(n)))
        .find(|p| !p.exists())
        .unwrap_or_else(|| dir.join(stem))
}

fn split_name(path: &Path) -> (String, String) {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    (stem, ext)
}

/// Moves a file or folder into `dir`, its `.meta` with it (so it keeps its GUID). Returns
/// where it went.
pub fn move_asset(src: &Path, dir: &Path) -> Result<PathBuf, String> {
    if dir.starts_with(src) {
        return Err("A folder can't go inside itself".to_owned());
    }
    if src.parent() == Some(dir) {
        return Ok(src.to_owned());
    }
    let (stem, ext) = split_name(src);
    let target = if src.is_dir() {
        unique(
            dir,
            &src.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            "",
        )
    } else {
        unique(dir, &stem, &ext)
    };
    rename_with_meta(src, &target)?;
    Ok(target)
}

/// Renames a file or a folder, with its `.meta`. A file keeps its extension unless `name`
/// ends in one of its own (see [`own_extension`]): `Tree v1.2` makes `Tree v1.2.png`.
pub fn rename_asset(src: &Path, name: &str) -> Result<PathBuf, String> {
    // Windows drops a name's trailing dots and spaces: dropped here first, the `.meta` is
    // named as the file ends up.
    let name = name.trim().trim_end_matches(['.', ' ']);
    if name.is_empty() || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err(format!("\"{name}\" can't be a file name"));
    }
    let (_, ext) = split_name(src);
    let mut file = name.to_owned();
    if !src.is_dir() && !ext.is_empty() && !own_extension(name, &ext) {
        file = format!("{name}.{ext}");
    }
    let target = src.with_file_name(file);
    if target == src {
        return Ok(target);
    }
    // Only the case changed ("rock" to "Rock"): where names don't tell case apart, the target
    // "exists" as the file itself.
    if target.exists() && !same_file(src, &target) {
        return Err(format!("{} already exists", target.display()));
    }
    rename_with_meta(src, &target)?;
    Ok(target)
}

/// Whether a file's new `name` ends in an extension of its own: the file's (`ext`, in any
/// case), or another one assets are known by (`Rock.jpg`). What follows a dot in `Tree v1.2`
/// or `hero.idle` is part of the name.
fn own_extension(name: &str, ext: &str) -> bool {
    let path = Path::new(name);
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext) || AssetKind::of(path) != AssetKind::Other)
}

/// Whether two paths name the same file (one spelled with other letter case, where the file
/// system doesn't tell case apart).
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn rename_with_meta(src: &Path, target: &Path) -> Result<(), String> {
    std::fs::rename(src, target).map_err(|e| format!("{}: {e}", src.display()))?;
    let meta = meta_path(src);
    if meta.exists() {
        let _ = std::fs::rename(&meta, meta_path(target));
    }
    Ok(())
}

/// A copy of a file next to it ("Rock 1.png"), which gets a GUID of its own.
pub fn duplicate_asset(src: &Path) -> Result<PathBuf, String> {
    if src.is_dir() {
        return Err("Folders can't be duplicated yet".to_owned());
    }
    let (stem, ext) = split_name(src);
    let dir = src.parent().unwrap_or(Path::new("."));
    let target = unique(dir, &stem, &ext);
    std::fs::copy(src, &target).map_err(|e| format!("{}: {e}", src.display()))?;
    Ok(target)
}

/// Copies files from outside the project into `dir`.
pub fn import_files(files: &[PathBuf], dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for f in files {
        if f.is_dir() {
            continue;
        }
        let (stem, ext) = split_name(f);
        let target = unique(dir, &stem, &ext);
        std::fs::copy(f, &target).map_err(|e| format!("{}: {e}", f.display()))?;
        out.push(target);
    }
    Ok(out)
}

enum Menu {
    ExportPackage(Vec<PathBuf>),
    ImportPackage,
    NewFolder(PathBuf),
    NewScript(PathBuf),
    /// Convert to Visual Script: a `.uscriptgraph` beside the script.
    ToVisual(PathBuf),
    NewScene(PathBuf),
    NewInputActions(PathBuf),
    NewMaterial(PathBuf),
    NewRenderTexture(PathBuf),
    /// A lookup table that changes nothing, as an image (to grade in an image editor).
    NewNeutralLut(PathBuf),
    /// A text asset: its folder, its name and extension, its contents.
    NewText(PathBuf, &'static str, &'static str, fn() -> String),
    Reveal(PathBuf),
    Open(PathBuf),
    Delete(PathBuf),
    References(PathBuf),
    Rename(PathBuf),
    Duplicate(PathBuf),
    Move(PathBuf, PathBuf),
    /// Renamed: from, to.
    Renamed(PathBuf, PathBuf),
    Prefabs(PathBuf, Vec<EntityId>),
    Variant(PathBuf),
    Impostor(PathBuf),
    Import(Vec<PathBuf>, PathBuf),
    Fail(String),
    Refresh,
}

impl ProjectBrowser {
    /// Moves `path` (a file with its `.meta`, or a folder) to the trash.
    pub fn delete(&mut self, path: &Path) -> Action {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match umbara_assets::trash(path) {
            Ok(()) => {
                if self.selected.as_deref() == Some(path) {
                    self.selected = None;
                }
                self.refresh();
                Action::Info(format!("Moved {name} to the trash"))
            }
            Err(e) => Action::Error(format!("{name}: {e}")),
        }
    }

    /// What the search box holds (as if typed).
    pub fn set_search(&mut self, text: &str) {
        self.search = text.to_owned();
    }

    /// The file or folder selected in the panel (the one the Inspector shows).
    pub fn selected(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    /// Every file and folder selected, in the order they were picked.
    pub fn selection(&self) -> Vec<PathBuf> {
        match &self.selected {
            Some(s) if self.picked.contains(s) => self.picked.clone(),
            Some(s) => vec![s.clone()],
            None => Vec::new(),
        }
    }

    /// Whether `path` is selected (alone, or with others).
    fn is_selected(&self, path: &Path) -> bool {
        match &self.selected {
            Some(s) if s == path => true,
            Some(s) => self.picked.contains(s) && self.picked.iter().any(|p| p == path),
            None => false,
        }
    }

    /// `set` selected: the last of it the one the Inspector shows.
    fn select_set(&mut self, set: Vec<PathBuf>) {
        self.selected = set.last().cloned();
        self.picked = if set.len() > 1 { set } else { Vec::new() };
    }

    /// A click on `path`, one of `order` (the tiles as shown): it alone; with `ctrl`, into the
    /// selection or out of it; with `shift`, the tiles from the last one clicked to it (added
    /// to the selection with `ctrl` too).
    pub fn click_select(&mut self, path: &Path, order: &[PathBuf], ctrl: bool, shift: bool) {
        let mut set = if ctrl { self.selection() } else { Vec::new() };
        let from = self.anchor.clone().or_else(|| self.selected.clone());
        let range = from.and_then(|a| {
            let i = order.iter().position(|p| *p == a)?;
            let j = order.iter().position(|p| p == path)?;
            Some((i.min(j), i.max(j)))
        });
        if shift && let Some((lo, hi)) = range {
            for p in &order[lo..=hi] {
                if let Some(k) = set.iter().position(|q| q == p) {
                    set.remove(k);
                }
                set.push(p.clone());
            }
            // The one clicked last is the Inspector's; the range's start stays where it was.
            if let Some(k) = set.iter().position(|q| q == path) {
                let p = set.remove(k);
                set.push(p);
            }
            self.select_set(set);
            return;
        }
        if ctrl && let Some(k) = set.iter().position(|q| q == path) {
            set.remove(k);
        } else {
            set.push(path.to_owned());
        }
        self.anchor = Some(path.to_owned());
        self.select_set(set);
    }

    /// The tiles `area` touches selected (added to `base`: the selection before, Ctrl held).
    fn band_select(&mut self, area: Rect, base: &[PathBuf]) {
        let mut set = base.to_vec();
        for (p, r) in &self.tile_rects {
            if r.intersects(area) && !set.contains(p) {
                set.push(p.clone());
            }
        }
        self.anchor = set.first().cloned();
        self.select_set(set);
    }

    /// Whether an item was clicked since this was last asked.
    pub fn take_clicked(&mut self) -> bool {
        std::mem::take(&mut self.clicked)
    }

    pub fn refresh(&mut self) {
        self.listing = None;
        self.folders.clear();
    }

    /// Forgets folders of another project.
    pub fn reset(&mut self) {
        *self = ProjectBrowser::default();
    }

    /// The folder shown, if one was opened.
    pub fn current_dir(&self) -> Option<PathBuf> {
        self.current.clone()
    }

    /// Shows `path` (its folder open, it selected and flashing), a "ping".
    pub fn ping(&mut self, path: &Path) {
        if let Some(dir) = path.parent() {
            self.current = Some(dir.to_owned());
            let mut up = dir.parent();
            while let Some(d) = up {
                self.expanded.insert(d.to_owned());
                up = d.parent();
            }
        }
        self.search.clear();
        self.selected = Some(path.to_owned());
        self.pinged = Some((path.to_owned(), Instant::now()));
        self.refresh();
    }

    /// `tree_w` is the folder tree's width until it's dragged: the Hierarchy's, so the two line
    /// up. `focused`: the panel has the keyboard (it was clicked last).
    pub fn ui(&mut self, ui: &mut Ui, assets: &Path, tree_w: f32, focused: bool) -> Option<Action> {
        let t = Tokens::get(ui.ctx());
        // A rename the Enter key ends isn't also an Enter that opens.
        let was_renaming = self.renaming.is_some();
        let current = self
            .current
            .clone()
            .filter(|c| c.starts_with(assets) && c.is_dir())
            .unwrap_or_else(|| assets.to_owned());
        let mut menu = None;

        // The tree and the tiles side by side, split by a line that can be dragged.
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let wanted = if self.tree_w > 0.0 {
            self.tree_w
        } else {
            tree_w
        };
        let tree_w = wanted.clamp(120.0, (full.width() - 200.0).max(120.0));
        let split_x = full.left() + tree_w;
        let tree_rect = Rect::from_min_max(full.min, pos2(split_x, full.bottom()));
        let grid_rect = Rect::from_min_max(pos2(split_x + 1.0, full.top()), full.max);
        let handle = ui.interact(
            Rect::from_min_max(
                pos2(split_x - 3.0, full.top()),
                pos2(split_x + 3.0, full.bottom()),
            ),
            ui.id().with("project-split"),
            Sense::drag(),
        );
        if handle.dragged() {
            self.tree_w = tree_w + handle.drag_delta().x;
        }
        if handle.hovered() || handle.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        ui.painter()
            .vline(split_x, full.y_range(), egui::Stroke::new(1.0, t.separator));

        // Files from the system's file manager: imported into the open folder.
        let pointer_in = ui
            .ctx()
            .pointer_hover_pos()
            .is_some_and(|p| full.contains(p));
        let (hovering_files, dropped) = ui.ctx().input(|i| {
            (
                !i.raw.hovered_files.is_empty(),
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_owned())
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect::<Vec<_>>(),
            )
        });
        if hovering_files && pointer_in {
            ui.painter().rect_stroke(
                full.shrink(1.0),
                0.0,
                egui::Stroke::new(2.0, t.accent),
                egui::StrokeKind::Inside,
            );
        }
        if !dropped.is_empty() && pointer_in {
            menu = Some(Menu::Import(dropped, current.clone()));
        }

        let clip = ui.clip_rect();
        let mut child = |rect: Rect| {
            let mut c = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            c.set_clip_rect(rect.intersect(clip));
            c
        };

        let mut tree_ui = child(tree_rect);
        egui::ScrollArea::vertical()
            .id_salt("project-tree")
            .auto_shrink(false)
            .show(&mut tree_ui, |ui| {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                self.tree_rows.clear();
                self.tree_row(ui, assets, "Assets", 0, &current, &mut menu);
            });
        self.tree_scroll = false;

        let mut grid_ui = child(grid_rect);
        let ui = &mut grid_ui;
        self.breadcrumbs(ui, assets, &current);
        let searching = !self.search.trim().is_empty();
        let listing_dir = self.listing.as_ref().map(|(d, _)| d.clone());
        let key = if searching {
            assets.join(format!("?{}", self.search.trim()))
        } else {
            current.clone()
        };
        if listing_dir.as_deref() != Some(key.as_path()) {
            let items = if searching {
                search(assets, self.search.trim())
            } else {
                read_dir(&current)
            };
            self.listing = Some((key, items));
        }
        let items = self.listing.take().unwrap_or_default();
        self.order = items.1.iter().map(|it| it.path.clone()).collect();
        let now = Instant::now();
        if self
            .pinged
            .as_ref()
            .is_some_and(|(_, at)| now - *at > Duration::from_millis(1500))
        {
            self.pinged = None;
        }
        let mut grid_per_row = 1;
        egui::ScrollArea::vertical()
            .id_salt("project-grid")
            .auto_shrink(false)
            .show(ui, |ui| {
                let empty = ui.interact(
                    ui.max_rect(),
                    ui.id().with("empty"),
                    Sense::click_and_drag(),
                );
                let corner = ui.max_rect().min;
                let ctrl = ui.input(|i| i.modifiers.command);
                if empty.clicked() && !ctrl {
                    self.select_set(Vec::new());
                    self.tree_keys = false;
                }
                // A box dragged from between the tiles (it starts where it was pressed).
                if empty.drag_started()
                    && let Some(at) = ui.input(|i| i.pointer.press_origin())
                {
                    let base = if ctrl { self.selection() } else { Vec::new() };
                    self.band = Some((at - corner, base));
                    self.tree_keys = false;
                }
                self.tile_rects.clear();
                if empty.dnd_hover_payload::<EntityDrag>().is_some() {
                    ui.painter().rect_stroke(
                        ui.max_rect().shrink(2.0),
                        t.radius,
                        egui::Stroke::new(1.5, crate::inspector::PREFAB_BLUE),
                        egui::StrokeKind::Inside,
                    );
                }
                egui::Popup::context_menu(&empty)
                    .style(theme::menu_style)
                    .show(|ui| folder_menu(ui, &current, &mut menu));
                if items.1.is_empty() {
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        let text = if searching {
                            "Nothing matches"
                        } else {
                            "This folder is empty"
                        };
                        ui.label(RichText::new(text).color(t.text_faint));
                    });
                }
                ui.add_space(8.0);
                let per_row = (((ui.available_width() - 16.0) / TILE.x).floor() as usize).max(1);
                grid_per_row = per_row;
                for row in items.1.chunks(per_row) {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for item in row {
                            self.tile(ui, item, &mut menu);
                        }
                    });
                }
                if let Some((start, base)) = self.band.clone() {
                    if let Some(now) = ui.input(|i| i.pointer.latest_pos()) {
                        let area = Rect::from_two_pos(corner + start, now);
                        self.band_select(area, &base);
                        ui.painter().rect(
                            area,
                            2.0,
                            t.accent.gamma_multiply(0.12),
                            egui::Stroke::new(1.0, t.accent.gamma_multiply(0.8)),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if !empty.dragged() {
                        self.band = None;
                    }
                }
                // Entities let go over the space between the files (a folder under the
                // pointer took them first): prefabs in the folder shown.
                if menu.is_none()
                    && let Some(p) = crate::widgets::dropped::<EntityDrag>(&empty)
                {
                    menu = Some(Menu::Prefabs(current.clone(), p.0.clone()));
                }
            });
        self.scroll_to = false;
        if self.pinged.is_some() {
            ui.ctx().request_repaint();
        }

        // The keyboard, when the panel has it.
        let typing = ui.ctx().egui_wants_keyboard_input();
        if focused && !typing && !was_renaming && self.renaming.is_none() && self.tree_keys {
            // In the tree: up and down a folder, left and right close and open them.
            let arrow = ui.input(|i| {
                [
                    egui::Key::ArrowLeft,
                    egui::Key::ArrowRight,
                    egui::Key::ArrowUp,
                    egui::Key::ArrowDown,
                ]
                .into_iter()
                .find(|k| i.key_pressed(*k) && i.modifiers.is_none())
            });
            if let Some(key) = arrow {
                self.tree_arrow(key, &current);
                ui.ctx().request_repaint();
            }
        } else if focused && !typing && !was_renaming && self.renaming.is_none() {
            // The arrows move through the tiles; Enter opens the selected one.
            let (arrow, enter, all) = ui.input(|i| {
                let arrow = [
                    egui::Key::ArrowLeft,
                    egui::Key::ArrowRight,
                    egui::Key::ArrowUp,
                    egui::Key::ArrowDown,
                ]
                .into_iter()
                .find(|k| i.key_pressed(*k) && i.modifiers.is_none());
                (
                    arrow,
                    i.key_pressed(egui::Key::Enter),
                    i.modifiers.command && i.key_pressed(egui::Key::A),
                )
            });
            if all {
                let every: Vec<PathBuf> = items.1.iter().map(|it| it.path.clone()).collect();
                self.anchor = every.first().cloned();
                self.select_set(every);
                ui.ctx().request_repaint();
            }
            let current_index = self
                .selected
                .as_ref()
                .and_then(|s| items.1.iter().position(|it| it.path == *s));
            if let Some(key) = arrow
                && let Some(j) = grid_step(items.1.len(), grid_per_row, current_index, key)
            {
                self.select_set(vec![items.1[j].path.clone()]);
                self.anchor = self.selected.clone();
                self.clicked = true;
                self.scroll_to = true;
                ui.ctx().request_repaint();
            }
            if enter && let Some(sel) = self.selected.clone() {
                menu = Some(Menu::Open(sel));
            }
        }
        self.listing = Some(items);
        if focused
            && !typing
            && self.renaming.is_none()
            && let Some(sel) = self.selected.clone()
        {
            let (cmd, f2, d, del) = ui.input(|i| {
                (
                    i.modifiers.command,
                    i.key_pressed(egui::Key::F2),
                    i.key_pressed(egui::Key::D),
                    i.key_pressed(egui::Key::Delete),
                )
            });
            if f2 {
                menu = Some(Menu::Rename(sel));
            } else if cmd && d {
                menu = Some(Menu::Duplicate(sel));
            } else if del {
                menu = Some(Menu::Delete(sel));
            }
        }

        let action = self.run(menu?, &current);
        self.refresh();
        action
    }

    fn run(&mut self, menu: Menu, current: &Path) -> Option<Action> {
        let error = |e: String| Some(Action::Error(e));
        match menu {
            Menu::NewFolder(dir) => {
                let path = unique(&dir, "New Folder", "");
                match std::fs::create_dir(&path) {
                    Ok(()) => {
                        self.selected = Some(path.clone());
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        self.renaming = Some((path, name));
                        None
                    }
                    Err(e) => error(format!("{}: {e}", path.display())),
                }
            }
            Menu::NewScript(dir) => {
                let path = unique(&dir, "NewScript", "luau");
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().replace(' ', ""))
                    .unwrap_or_default();
                let text = format!(
                    "--!strict\nlocal {stem} = GameScript()\n\n-- Fields like this one show in the inspector.\n{stem}.speed = 1.0\n\nfunction {stem}:start()\nend\n\nfunction {stem}:update(dt: number)\nend\n\nreturn {stem}\n"
                );
                match umbara_assets::write_atomic(&path, text) {
                    Ok(()) => {
                        self.selected = Some(path);
                        Some(Action::Changed)
                    }
                    Err(e) => error(format!("{}: {e}", path.display())),
                }
            }
            Menu::NewScene(dir) => {
                let path = unique(&dir, "New Scene", "uscene");
                match umbara_assets::write_atomic(&path, new_scene_text()) {
                    Ok(()) => {
                        self.selected = Some(path);
                        Some(Action::Changed)
                    }
                    Err(e) => error(format!("{}: {e}", path.display())),
                }
            }
            Menu::NewInputActions(dir) => {
                let path = unique(&dir, "Input", "uinput");
                let text = umbara_script::InputActions::default()
                    .to_ron()
                    .unwrap_or_default();
                match umbara_assets::write_atomic(&path, text) {
                    Ok(()) => {
                        self.selected = Some(path);
                        Some(Action::Changed)
                    }
                    Err(e) => error(format!("{}: {e}", path.display())),
                }
            }
            Menu::ToVisual(script) => {
                let converted = std::fs::read_to_string(&script)
                    .map_err(|e| e.to_string())
                    .and_then(|src| umbara_script::visual::convert::convert(&src));
                match converted {
                    Ok(c) => {
                        let dir = script.parent().map(Path::to_path_buf).unwrap_or_default();
                        let stem = script
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let path = unique(&dir, &stem, "uscriptgraph");
                        let written = c.graph.to_ron().and_then(|t| {
                            umbara_assets::write_atomic(&path, t).map_err(|e| e.to_string())
                        });
                        match written {
                            Ok(()) => {
                                self.selected = Some(path.clone());
                                let kept = if c.as_code == 0 {
                                    String::new()
                                } else {
                                    format!(", {} kept as Code nodes", c.as_code)
                                };
                                let message = format!(
                                    "{} made from {}: {} nodes{kept}. The script is as it was;                                      entities using it go on using it.",
                                    path.file_name()
                                        .map(|n| n.to_string_lossy())
                                        .unwrap_or_default(),
                                    script
                                        .file_name()
                                        .map(|n| n.to_string_lossy())
                                        .unwrap_or_default(),
                                    c.graph.nodes.len(),
                                );
                                Some(Action::Converted(path, message))
                            }
                            Err(e) => error(format!("{}: {e}", path.display())),
                        }
                    }
                    Err(e) => error(format!("{}: {e}", script.display())),
                }
            }
            Menu::NewText(dir, name, ext, text) => {
                let path = unique(&dir, name, ext);
                match umbara_assets::write_atomic(&path, text()) {
                    Ok(()) => {
                        self.selected = Some(path);
                        Some(Action::Changed)
                    }
                    Err(e) => error(format!("{}: {e}", path.display())),
                }
            }
            Menu::NewMaterial(dir) => {
                let path = unique(&dir, "New Material", "umat");
                match umbara_assets::write_atomic(
                    &path,
                    crate::asset_inspector::new_material_text(),
                ) {
                    Ok(()) => {
                        self.selected = Some(path);
                        Some(Action::Changed)
                    }
                    Err(e) => error(format!("{}: {e}", path.display())),
                }
            }
            Menu::NewNeutralLut(dir) => {
                let path = unique(&dir, "Neutral LUT", "png");
                let written = umbara_assets::pak::encode_png(&umbara_assets::lut::neutral(32))
                    .and_then(|png| {
                        umbara_assets::write_atomic(&path, png)
                            .map_err(|e| format!("{}: {e}", path.display()))
                    })
                    .and_then(|()| {
                        umbara_assets::write_texture_meta(
                            &path,
                            umbara_assets::TextureImport::lookup(),
                        )
                    });
                match written {
                    Ok(()) => {
                        self.selected = Some(path);
                        Some(Action::Changed)
                    }
                    Err(e) => error(e),
                }
            }
            Menu::NewRenderTexture(dir) => {
                let (path, text) = (
                    unique(&dir, "New Render Texture", "urt"),
                    crate::asset_inspector::new_render_texture_text(),
                );
                match umbara_assets::write_atomic(&path, text) {
                    Ok(()) => {
                        self.selected = Some(path);
                        Some(Action::Changed)
                    }
                    Err(e) => error(format!("{}: {e}", path.display())),
                }
            }
            Menu::Reveal(path) => reveal(&path).err().map(Action::Error),
            Menu::Open(path) => {
                if path.is_dir() {
                    self.expanded.insert(current.to_owned());
                    self.search.clear();
                    self.current = Some(path);
                    None
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case(umbara_assets::package::EXT))
                {
                    Some(Action::OpenPackage(path))
                } else {
                    match AssetKind::of(&path) {
                        AssetKind::Scene => Some(Action::OpenScene(path)),
                        AssetKind::Prefab => Some(Action::OpenPrefab(path)),
                        AssetKind::InputActions => Some(Action::OpenInputActions(path)),
                        AssetKind::Model => Some(Action::Instantiate(path)),
                        AssetKind::Script | AssetKind::Shader => Some(Action::OpenScript(path)),
                        AssetKind::ShaderGraph => Some(Action::OpenShaderGraph(path)),
                        // A compiled module: nothing to open it in.
                        AssetKind::WasmModule | AssetKind::TerrainData => None,
                        AssetKind::Animator => Some(Action::OpenAnimator(path)),
                        _ => open::that_detached(&path)
                            .err()
                            .map(|e| Action::Error(format!("{}: {e}", path.display()))),
                    }
                }
            }
            Menu::Delete(path) => Some(Action::Delete(path)),
            Menu::References(path) => Some(Action::FindReferences(path)),
            Menu::ExportPackage(paths) => Some(Action::ExportPackage(paths)),
            Menu::ImportPackage => Some(Action::ImportPackage),
            Menu::Rename(path) => {
                let name = path
                    .file_stem()
                    .filter(|_| !path.is_dir())
                    .or_else(|| path.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.renaming = Some((path, name));
                None
            }
            Menu::Duplicate(path) => match duplicate_asset(&path) {
                Ok(copy) => {
                    self.selected = Some(copy);
                    Some(Action::Changed)
                }
                Err(e) => error(e),
            },
            Menu::Move(src, dir) => match move_asset(&src, &dir) {
                Ok(to) => {
                    self.selected = Some(to.clone());
                    Some(Action::Moved { from: src, to })
                }
                Err(e) => error(e),
            },
            Menu::Renamed(from, to) => Some(Action::Moved { from, to }),
            Menu::Prefabs(dir, ids) => Some(Action::CreatePrefabs { dir, ids }),
            Menu::Variant(path) => Some(Action::CreateVariant(path)),
            Menu::Impostor(path) => Some(Action::CreateImpostor(path)),
            Menu::Import(files, dir) => match import_files(&files, &dir) {
                Ok(done) => {
                    let n = done.len();
                    self.selected = done.into_iter().last();
                    Some(Action::Info(format!(
                        "Imported {n} file{}",
                        if n == 1 { "" } else { "s" }
                    )))
                }
                Err(e) => error(e),
            },
            Menu::Fail(e) => error(e),
            Menu::Refresh => Some(Action::Changed),
        }
    }

    fn tree_row(
        &mut self,
        ui: &mut Ui,
        dir: &Path,
        label: &str,
        depth: usize,
        current: &Path,
        menu: &mut Option<Menu>,
    ) {
        let t = Tokens::get(ui.ctx());
        let children = self
            .folders
            .entry(dir.to_owned())
            .or_insert_with(|| subfolders(dir))
            .clone();
        let open = depth == 0 || self.expanded.contains(dir);
        self.tree_rows
            .push((dir.to_owned(), depth, !children.is_empty()));
        let (rect, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
        if dir == current && self.tree_scroll {
            ui.scroll_to_rect(rect, None);
        }
        let dropping = resp.dnd_hover_payload::<AssetDrag>().is_some()
            || resp.dnd_hover_payload::<EntityDrag>().is_some();
        if dir == current && self.search.trim().is_empty() {
            ui.painter().rect_filled(rect, 0.0, t.row_selected);
        } else if resp.hovered() || dropping {
            ui.painter()
                .rect_filled(rect, 0.0, t.hover.gamma_multiply(0.6));
        }
        let x = rect.left() + 8.0 + depth as f32 * 14.0;
        let y = rect.center().y;
        let chevron = Rect::from_center_size(pos2(x + 6.0, y), vec2(14.0, ROW_H));
        let mut toggled = false;
        if !children.is_empty() {
            let c = ui.interact(chevron, resp.id.with("chevron"), Sense::click());
            icons::paint(
                ui,
                chevron,
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.0,
                t.text_faint,
            );
            if c.clicked() && depth > 0 {
                toggled = true;
                if !self.expanded.remove(dir) {
                    self.expanded.insert(dir.to_owned());
                }
            }
        }
        let icon = Rect::from_center_size(pos2(x + 22.0, y), vec2(14.0, 14.0));
        icons::paint(
            ui,
            icon,
            if open && !children.is_empty() {
                "folder-open"
            } else {
                "folder"
            },
            14.0,
            FOLDER,
        );
        ui.painter().text(
            pos2(x + 34.0, y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(12.5),
            if dir == current { t.text } else { t.text_dim },
        );
        if resp.clicked() && !toggled {
            self.search.clear();
            self.current = Some(dir.to_owned());
        }
        if resp.clicked() || toggled {
            self.tree_keys = true;
        }
        if resp.double_clicked() && depth > 0 && !self.expanded.remove(dir) {
            self.expanded.insert(dir.to_owned());
        }
        if let Some(p) = crate::widgets::dropped::<AssetDrag>(&resp) {
            *menu = Some(Menu::Move(p.0.clone(), dir.to_owned()));
        }
        if let Some(p) = crate::widgets::dropped::<EntityDrag>(&resp) {
            *menu = Some(Menu::Prefabs(dir.to_owned(), p.0.clone()));
        }
        if open {
            for child in children {
                let name = child
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.tree_row(ui, &child, &name, depth + 1, current, menu);
            }
        }
    }

    /// An arrow key in the folder tree: another folder shown, or `current` opened or closed.
    fn tree_arrow(&mut self, key: egui::Key, current: &Path) {
        let rows: Vec<(usize, usize)> = self
            .tree_rows
            .iter()
            .enumerate()
            .map(|(i, r)| (i, r.1))
            .collect();
        let at = self.tree_rows.iter().position(|r| r.0 == current);
        let (depth, has_children) =
            at.map_or((0, false), |i| (self.tree_rows[i].1, self.tree_rows[i].2));
        // The root (Assets) is always open.
        let expanded = depth == 0 || self.expanded.contains(current);
        let parent = at.and_then(|i| (0..i).rev().find(|&j| self.tree_rows[j].1 + 1 == depth));
        let (to, open) =
            crate::hierarchy::arrow_step(&rows, at, key, expanded, has_children, parent);
        match open {
            Some(true) => {
                self.expanded.insert(current.to_owned());
            }
            Some(false) if depth > 0 => {
                self.expanded.remove(current);
            }
            _ => {}
        }
        if let Some(path) = to.and_then(|i| self.tree_rows.get(i)).map(|r| r.0.clone())
            && path != current
        {
            self.search.clear();
            self.current = Some(path);
            self.tree_scroll = true;
        }
    }

    /// "Assets › Scenes › Levels", each part a link to that folder, and the search box.
    fn breadcrumbs(&mut self, ui: &mut Ui, assets: &Path, current: &Path) {
        let t = Tokens::get(ui.ctx());
        let mut parts = vec![(assets.to_owned(), "Assets".to_owned())];
        if let Ok(rel) = current.strip_prefix(assets) {
            let mut p = assets.to_owned();
            for c in rel.components() {
                p.push(c);
                parts.push((p.clone(), c.as_os_str().to_string_lossy().into_owned()));
            }
        }
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(10, 0))
            .show(ui, |ui| {
                let size = vec2(ui.available_width(), 30.0);
                ui.allocate_ui_with_layout(
                    size,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let up = current != assets;
                        ui.add_enabled_ui(up, |ui| {
                            if icons::small_button(ui, "arrow-up", "Up one folder").clicked() {
                                self.current = current.parent().map(Path::to_owned);
                            }
                        });
                        ui.add_space(4.0);
                        let n = parts.len();
                        for (i, (path, name)) in parts.into_iter().enumerate() {
                            let last = i + 1 == n;
                            let text = RichText::new(name).size(12.0).color(if last {
                                t.text
                            } else {
                                t.text_dim
                            });
                            if ui.add(egui::Button::new(text).frame(false)).clicked() {
                                self.search.clear();
                                self.current = Some(path);
                            }
                            if !last {
                                icons::inline(ui, "chevron-right", 11.0, t.text_faint);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            widgets::search_field(ui, &mut self.search, "Search", 180.0);
                        });
                    },
                );
            });
        let r = ui.cursor();
        ui.painter().hline(
            r.x_range(),
            r.top(),
            egui::Stroke::new(1.0, t.separator.gamma_multiply(0.7)),
        );
    }

    fn tile(&mut self, ui: &mut Ui, item: &Item, menu: &mut Option<Menu>) {
        let t = Tokens::get(ui.ctx());
        let (rect, resp) = ui.allocate_exact_size(TILE, Sense::click_and_drag());
        // Files and folders can be dragged to folders, files to the scene, the hierarchy and
        // inspector fields.
        resp.dnd_set_drag_payload(AssetDrag(item.path.clone()));
        if resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        self.tile_rects.push((item.path.clone(), rect));
        let is_selected = self.is_selected(&item.path);
        let pinged = self.pinged.as_ref().is_some_and(|(p, _)| *p == item.path);
        let dropping = item.is_dir
            && (resp.dnd_hover_payload::<AssetDrag>().is_some()
                || resp.dnd_hover_payload::<EntityDrag>().is_some());
        let p = ui.painter();
        if pinged {
            p.rect_stroke(
                rect.shrink(2.0),
                t.radius,
                egui::Stroke::new(2.0, HOVERED_PING),
                egui::StrokeKind::Inside,
            );
        }
        if is_selected && self.scroll_to {
            ui.scroll_to_rect(rect, None);
        }
        if is_selected {
            p.rect_filled(rect.shrink(2.0), t.radius, t.row_selected);
        } else if resp.hovered() || dropping {
            p.rect_filled(rect.shrink(2.0), t.radius, t.hover.gamma_multiply(0.6));
        }
        let icon_rect =
            Rect::from_center_size(pos2(rect.center().x, rect.top() + 32.0), vec2(44.0, 44.0));
        let kind = AssetKind::of(&item.path);
        // Asked for only while it shows (a folder of thousands made them all).
        if !item.is_dir && has_thumbnail(kind) && ui.is_rect_visible(rect) {
            self.wanted.push(item.path.clone());
        }
        let thumb = self
            .thumbs
            .get(&item.path)
            .filter(|_| !item.is_dir)
            .copied();
        if let Some((tex, disc)) = thumb {
            if disc {
                let r = crate::preview::thumbnail_disc() * icon_rect.height() * 0.5;
                crate::preview::paint_disc(ui.painter(), tex, icon_rect, icon_rect.center(), r);
            } else {
                egui::Image::new((tex, icon_rect.size()))
                    .corner_radius(3.0)
                    .paint_at(ui, icon_rect);
            }
        } else {
            let (icon, color) = if item.is_dir {
                ("folder", FOLDER)
            } else {
                file_icon(&item.name, &t)
            };
            icons::paint(ui, icon_rect, icon, 40.0, color);
        }
        let renaming = self.renaming.as_ref().is_some_and(|(p, _)| *p == item.path);
        if renaming {
            let edit_rect = Rect::from_min_size(
                pos2(rect.left() + 2.0, rect.top() + 58.0),
                vec2(TILE.x - 4.0, 20.0),
            );
            let mut done = None;
            if let Some((_, text)) = self.renaming.as_mut() {
                let edit = ui.put(
                    edit_rect,
                    egui::TextEdit::singleline(text).margin(egui::Margin::symmetric(6, 2)),
                );
                if !edit.has_focus() && !edit.lost_focus() {
                    edit.request_focus();
                }
                if edit.lost_focus() {
                    let commit = !ui.input(|i| i.key_pressed(egui::Key::Escape));
                    done = Some(commit.then(|| text.clone()));
                }
            }
            if let Some(result) = done {
                self.renaming = None;
                if let Some(name) = result {
                    match rename_asset(&item.path, &name) {
                        Ok(to) => {
                            self.selected = Some(to.clone());
                            *menu = Some(Menu::Renamed(item.path.clone(), to));
                        }

                        Err(e) => *menu = Some(Menu::Fail(e)),
                    }
                }
            }
        } else {
            // The name under the icon, on up to two lines, cut short with an ellipsis. A
            // model's or prefab's picture is a render of it: its kind's icon leads its name.
            let kind_icon = (thumb.is_some()
                && matches!(kind, AssetKind::Model | AssetKind::Prefab))
            .then(|| file_icon(&item.name, &t));
            let font = egui::FontId::proportional(11.5);
            let mut job = egui::text::LayoutJob::default();
            // The icon's room: glyphs drawn see-through (a centred row drops leading spaces).
            const ROOM: &str = "__\u{2009}";
            if kind_icon.is_some() {
                job.append(
                    ROOM,
                    0.0,
                    egui::TextFormat::simple(font.clone(), Color32::TRANSPARENT),
                );
            }
            // A file's kind is its icon's (and its picture's): its name alone, without the
            // extension (the whole name in its tooltip).
            let shown = if item.is_dir {
                item.name.as_str()
            } else {
                Path::new(&item.name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&item.name)
            };
            job.append(
                shown,
                0.0,
                egui::TextFormat::simple(font, if is_selected { t.text } else { t.text_dim }),
            );
            job.wrap.max_width = TILE.x - 8.0;
            job.wrap.max_rows = 2;
            // Between words where it can (a word too long for a line still breaks).
            job.wrap.break_anywhere = false;
            job.wrap.overflow_character = Some('…');
            job.halign = egui::Align::Center;
            let galley = ui.painter().layout_job(job);
            let at = pos2(rect.center().x, rect.top() + 60.0);
            if let (Some((icon, color)), Some(first)) = (kind_icon, galley.rows.first())
                && let (Some(a), Some(b)) = (first.row.glyphs.first(), first.row.glyphs.get(1))
            {
                let x =
                    at.x + first.pos.x + (a.logical_rect().min.x + b.logical_rect().max.x) / 2.0;
                icons::paint(
                    ui,
                    Rect::from_center_size(
                        pos2(x, at.y + first.rect().center().y),
                        vec2(11.0, 11.0),
                    ),
                    icon,
                    11.0,
                    color,
                );
            }
            ui.painter().galley(at, galley, t.text);
        }
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, is_selected, &item.name)
        });
        let resp = if resp.dragged() {
            resp
        } else {
            resp.on_hover_text(&item.name)
        };
        if resp.clicked() {
            let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
            let order = self.order.clone();
            self.click_select(&item.path, &order, ctrl, shift);
            self.clicked = true;
            self.tree_keys = false;
        } else if resp.secondary_clicked() {
            // Right-clicked within the selection, it stays (its menu acts on all of it).
            if !is_selected {
                self.select_set(vec![item.path.clone()]);
                self.anchor = self.selected.clone();
            }
            self.tree_keys = false;
        }
        if resp.double_clicked() {
            *menu = Some(Menu::Open(item.path.clone()));
        }
        // A long press renames it.
        if crate::widgets::long_press(ui, &resp) {
            self.selected = Some(item.path.clone());
            *menu = Some(Menu::Rename(item.path.clone()));
        }
        if item.is_dir {
            if let Some(p) = crate::widgets::dropped::<AssetDrag>(&resp)
                && p.0 != item.path
            {
                *menu = Some(Menu::Move(p.0.clone(), item.path.clone()));
            }
            if let Some(p) = crate::widgets::dropped::<EntityDrag>(&resp) {
                *menu = Some(Menu::Prefabs(item.path.clone(), p.0.clone()));
            }
        }
        let path = item.path.clone();
        let is_dir = item.is_dir;
        // What Export Package takes: the selection, when this is in it.
        let exported = if self.is_selected(&path) {
            self.selection()
        } else {
            vec![path.clone()]
        };
        egui::Popup::context_menu(&resp)
            .style(theme::menu_style)
            .show(|ui| {
                let entry = |ui: &mut Ui, label: &str, keys: &str| {
                    ui.add(egui::Button::new(label).shortcut_text(keys))
                        .clicked()
                };
                if entry(ui, "Open", "") {
                    *menu = Some(Menu::Open(path.clone()));
                }
                if path.extension().is_some_and(|e| e == "luau")
                    && ui
                        .button("Convert to Visual Script")
                        .on_hover_text(
                            "A visual script made from it, beside it (the script stays as it is)",
                        )
                        .clicked()
                {
                    *menu = Some(Menu::ToVisual(path.clone()));
                }
                if AssetKind::of(&path) == AssetKind::Prefab
                    && ui.button("Create Prefab Variant").clicked()
                {
                    *menu = Some(Menu::Variant(path.clone()));
                }
                if matches!(AssetKind::of(&path), AssetKind::Model | AssetKind::Prefab)
                    && ui.button("Create Impostor…").clicked()
                {
                    *menu = Some(Menu::Impostor(path.clone()));
                }
                if is_dir {
                    ui.separator();
                    folder_menu(ui, &path, menu);
                } else if ui.button(reveal_label()).clicked() {
                    *menu = Some(Menu::Reveal(path.clone()));
                }
                if ui.button("Find References").clicked() {
                    *menu = Some(Menu::References(path.clone()));
                }
                let (label, tip) = if exported.len() > 1 {
                    (
                        format!("Export Package ({} selected)…", exported.len()),
                        "A .umbarapkg of the selected files, with what they use, for other projects",
                    )
                } else {
                    (
                        "Export Package…".to_owned(),
                        "A .umbarapkg of it, with what it uses, for other projects",
                    )
                };
                if ui.button(label).on_hover_text(tip).clicked() {
                    *menu = Some(Menu::ExportPackage(exported.clone()));
                }
                ui.separator();
                if entry(ui, "Rename", "F2") {
                    *menu = Some(Menu::Rename(path.clone()));
                }
                if !is_dir && entry(ui, "Duplicate", "Ctrl+D") {
                    *menu = Some(Menu::Duplicate(path.clone()));
                }
                if entry(ui, "Delete", "Del") {
                    *menu = Some(Menu::Delete(path.clone()));
                }
            });
        resp.on_hover_text(item.name.clone());
    }
}

const HOVERED_PING: Color32 = Color32::from_rgb(250, 220, 80);

fn folder_menu(ui: &mut Ui, dir: &Path, menu: &mut Option<Menu>) {
    if ui.button("Import Package…").clicked() {
        *menu = Some(Menu::ImportPackage);
    }
    ui.menu_button("Create", |ui| {
        if ui.button("Folder").clicked() {
            *menu = Some(Menu::NewFolder(dir.to_owned()));
        }
        ui.separator();
        if ui.button("Luau Script").clicked() {
            *menu = Some(Menu::NewScript(dir.to_owned()));
        }
        if ui
            .button("Visual Script")
            .on_hover_text("A script made of nodes (compiled to Luau as the game reads it)")
            .clicked()
        {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "NewVisualScript",
                "uscriptgraph",
                crate::script_graph::new_graph_text,
            ));
        }
        if ui.button("Scene").clicked() {
            *menu = Some(Menu::NewScene(dir.to_owned()));
        }
        if ui.button("Input Actions").clicked() {
            *menu = Some(Menu::NewInputActions(dir.to_owned()));
        }
        ui.separator();
        if ui.button("Material").clicked() {
            *menu = Some(Menu::NewMaterial(dir.to_owned()));
        }
        if ui.button("Shader").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Shader",
                "ushader",
                crate::asset_inspector::new_shader_text,
            ));
        }
        ui.menu_button("Shader Graph", |ui| {
            if ui.button("Empty").clicked() {
                *menu = Some(Menu::NewText(
                    dir.to_owned(),
                    "New Shader Graph",
                    "ushadergraph",
                    crate::shader_graph::new_graph_text,
                ));
            }
            if ui
                .button("From Standard")
                .on_hover_text("Standard as a graph, with its properties: to change from there")
                .clicked()
            {
                *menu = Some(Menu::NewText(
                    dir.to_owned(),
                    "New Standard Graph",
                    "ushadergraph",
                    crate::shader_graph::new_standard_graph_text,
                ));
            }
            if ui
                .button("From Unlit")
                .on_hover_text("Unlit as a graph, with its properties: to change from there")
                .clicked()
            {
                *menu = Some(Menu::NewText(
                    dir.to_owned(),
                    "New Unlit Graph",
                    "ushadergraph",
                    crate::shader_graph::new_unlit_graph_text,
                ));
            }
        });
        if ui.button("Post-processing Shader Graph").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Effect Graph",
                "ushadergraph",
                crate::shader_graph::new_post_graph_text,
            ));
        }
        if ui.button("Post-processing Shader").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Effect",
                "ushader",
                crate::asset_inspector::new_post_shader_text,
            ));
        }
        if ui.button("Render Texture").clicked() {
            *menu = Some(Menu::NewRenderTexture(dir.to_owned()));
        }
        if ui
            .button("Neutral LUT")
            .on_hover_text(
                "A lookup table that changes nothing, as an image: grade a screenshot with it \
                 beside in an image editor, then use the graded strip in Color Grading.",
            )
            .clicked()
        {
            *menu = Some(Menu::NewNeutralLut(dir.to_owned()));
        }
        if ui.button("Animation Clip").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Animation",
                "uanim",
                crate::asset_inspector::new_animation_text,
            ));
        }
        if ui.button("Animator Controller").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Animator",
                "uanimator",
                crate::asset_inspector::new_animator_text,
            ));
        }
        ui.menu_button("Synth", |ui| {
            // Each its own text: a function each (a menu entry takes one).
            const MADE: [fn() -> String; 6] = [
                || umbara_audio::synth::TEMPLATE.to_owned(),
                || umbara_audio::synth::PRESETS[0].1.to_owned(),
                || umbara_audio::synth::PRESETS[1].1.to_owned(),
                || umbara_audio::synth::PRESETS[2].1.to_owned(),
                || umbara_audio::synth::PRESETS[3].1.to_owned(),
                || umbara_audio::synth::PRESETS[4].1.to_owned(),
            ];
            let names = ["Empty", "V8 Engine", "Wind", "Siren", "Laser", "Coin"];
            let files = ["New Synth", "V8", "Wind", "Siren", "Laser", "Coin"];
            for ((label, file), made) in names.into_iter().zip(files).zip(MADE) {
                if label == "V8 Engine" {
                    ui.separator();
                }
                if ui.button(label).clicked() {
                    *menu = Some(Menu::NewText(dir.to_owned(), file, "usynth", made));
                }
            }
        });
        if ui.button("Physics Material").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Physics Material",
                "uphysmat",
                crate::asset_inspector::new_physics_material_text,
            ));
        }
        if ui.button("Font Family").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Font Family",
                "ufont",
                crate::asset_inspector::new_font_family_text,
            ));
        }
        if ui.button("Text Style Sheet").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Text Style",
                "utextstyle",
                crate::asset_inspector::new_text_style_text,
            ));
        }
        if ui.button("Post-processing Profile").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "New Post Process",
                "upost",
                crate::asset_inspector::new_post_profile_text,
            ));
        }
        ui.separator();
        if ui.button("Graphics Settings").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "Graphics",
                "ugraphics",
                crate::asset_inspector::new_graphics_text,
            ));
        }
        if ui.button("Physics Settings").clicked() {
            *menu = Some(Menu::NewText(
                dir.to_owned(),
                "Physics",
                "uphysics",
                crate::asset_inspector::new_physics_text,
            ));
        }
    });
    ui.separator();
    if ui.button(reveal_label()).clicked() {
        *menu = Some(Menu::Reveal(dir.to_owned()));
    }
    if ui
        .add(
            egui::Button::new("Refresh").shortcut_text(crate::shortcuts::label(
                ui.ctx(),
                crate::shortcuts::Command::Refresh,
            )),
        )
        .clicked()
    {
        *menu = Some(Menu::Refresh);
    }
}

/// Shows `path` in the system's file manager: a file selected in its folder (Explorer,
/// Finder; elsewhere its folder opened), a folder opened.
pub fn reveal(path: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    if path.is_file() {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let full = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
            return std::process::Command::new("explorer")
                .raw_arg(explorer_select(&full))
                .spawn()
                .map(|_| ())
                .map_err(failed);
        }
        #[cfg(target_os = "macos")]
        {
            return std::process::Command::new("open")
                .arg("-R")
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(failed);
        }
    }
    let target = if path.is_dir() {
        path.to_owned()
    } else {
        path.parent()
            .map_or_else(|| path.to_owned(), Path::to_owned)
    };
    open::that_detached(&target).map_err(failed)
}

/// Explorer's argument selecting `path`: `/select,"C:\dir\file"`, quoted by hand (the
/// standard quoting wraps the switch too when the path has a space, and Explorer, not
/// reading it, opens Documents) and with backslashes (a forward slash it can't find).
#[cfg(any(windows, test))]
fn explorer_select(path: &Path) -> String {
    format!("/select,\"{}\"", path.to_string_lossy().replace('/', "\\"))
}

/// What the menu entry that shows a file in the system's file manager says.
pub fn reveal_label() -> &'static str {
    if cfg!(windows) {
        "Show in Explorer"
    } else if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else {
        "Open Containing Folder"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_by_extension() {
        let t = Tokens::for_kind(crate::theme::ThemeKind::Dark);
        assert_eq!(file_icon("player.luau", &t).0, "scroll-text");
        assert_eq!(file_icon("Main.USCENE", &t).0, "clapperboard");
        assert_eq!(file_icon("hero.png", &t).0, "image");
        assert_eq!(file_icon("Tower.uprefab", &t).0, "package");
        assert_eq!(file_icon("LICENSE", &t).0, "file");
    }

    /// Show in Explorer selects files in folders with spaces and paths joined with `/`:
    /// the path quoted after the switch, not the switch with it, and backslashes.
    #[test]
    fn explorer_selects_paths_with_spaces_and_forward_slashes() {
        assert_eq!(
            explorer_select(Path::new(
                "C:\\Umbara Projects\\Racing/Assets/Scenes/Demo.uscene"
            )),
            "/select,\"C:\\Umbara Projects\\Racing\\Assets\\Scenes\\Demo.uscene\""
        );
        assert_eq!(
            explorer_select(Path::new("D:\\a\\b.png")),
            "/select,\"D:\\a\\b.png\""
        );
    }

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("umbara-browser-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// Ctrl-clicks add files and take them out, Shift-clicks take the range from the last
    /// click, a plain click is alone again; a box takes the tiles it touches (added to what
    /// was selected, Ctrl held); one selected another way is alone.
    #[test]
    fn several_files_can_be_selected() {
        let order: Vec<PathBuf> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let pick =
            |names: &[usize]| -> Vec<PathBuf> { names.iter().map(|&i| order[i].clone()).collect() };
        let mut b = ProjectBrowser::default();
        b.click_select(&order[1], &order, false, false);
        assert_eq!(b.selection(), pick(&[1]));
        b.click_select(&order[3], &order, true, false);
        assert_eq!(b.selection(), pick(&[1, 3]));
        assert_eq!(
            b.selected(),
            Some(order[3].as_path()),
            "the last clicked, inspected"
        );
        assert!(b.is_selected(&order[1]) && !b.is_selected(&order[2]));
        b.click_select(&order[1], &order, true, false);
        assert_eq!(b.selection(), pick(&[3]), "Ctrl-clicked again: out");
        // Shift: from the last one clicked (b) to e, then to c.
        b.click_select(&order[4], &order, false, true);
        assert_eq!(b.selection(), pick(&[1, 2, 3, 4]));
        b.click_select(&order[2], &order, false, true);
        assert_eq!(b.selection(), pick(&[1, 2]));
        assert_eq!(b.selected(), Some(order[2].as_path()));
        b.click_select(&order[0], &order, false, false);
        assert_eq!(b.selection(), pick(&[0]), "a plain click: alone");

        // A box over b, c and d (tiles 100 wide in a row); with Ctrl, a stays.
        b.tile_rects = order
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let x = i as f32 * 100.0;
                (
                    p.clone(),
                    Rect::from_min_max(pos2(x, 0.0), pos2(x + 100.0, 100.0)),
                )
            })
            .collect();
        let area = Rect::from_min_max(pos2(150.0, 20.0), pos2(320.0, 40.0));
        b.band_select(area, &[]);
        assert_eq!(b.selection(), pick(&[1, 2, 3]));
        b.click_select(&order[0], &order, false, false);
        let base = b.selection();
        b.band_select(area, &base);
        assert_eq!(b.selection(), pick(&[0, 1, 2, 3]));

        // Selected another way (a rename, a ping): alone.
        b.selected = Some(PathBuf::from("z"));
        assert_eq!(b.selection(), [PathBuf::from("z")]);
        assert!(!b.is_selected(&order[0]));
    }

    #[test]
    fn the_arrow_keys_walk_the_grid() {
        use egui::Key;
        // 7 tiles, 3 to a row: 0 1 2 / 3 4 5 / 6.
        assert_eq!(grid_step(7, 3, None, Key::ArrowDown), Some(0));
        assert_eq!(grid_step(7, 3, Some(1), Key::ArrowRight), Some(2));
        assert_eq!(grid_step(7, 3, Some(6), Key::ArrowRight), None);
        assert_eq!(grid_step(7, 3, Some(0), Key::ArrowLeft), None);
        assert_eq!(grid_step(7, 3, Some(4), Key::ArrowUp), Some(1));
        assert_eq!(grid_step(7, 3, Some(1), Key::ArrowUp), None);
        assert_eq!(grid_step(7, 3, Some(1), Key::ArrowDown), Some(4));
        assert_eq!(
            grid_step(7, 3, Some(5), Key::ArrowDown),
            Some(6),
            "the short last row"
        );
        assert_eq!(grid_step(7, 3, Some(6), Key::ArrowDown), None);
        assert_eq!(grid_step(0, 3, None, Key::ArrowDown), None);
    }

    #[test]
    fn the_arrow_keys_walk_the_folder_tree() {
        use egui::Key;
        // Assets / B (open) / C, then D.
        let root = PathBuf::from("Assets");
        let (b, c, d) = (root.join("B"), root.join("B").join("C"), root.join("D"));
        let mut p = ProjectBrowser::default();
        p.expanded.insert(b.clone());
        p.tree_rows = vec![
            (root.clone(), 0, true),
            (b.clone(), 1, true),
            (c.clone(), 2, false),
            (d.clone(), 1, false),
        ];
        p.tree_arrow(Key::ArrowDown, &root);
        assert_eq!(p.current.as_deref(), Some(b.as_path()));
        p.tree_arrow(Key::ArrowRight, &b);
        assert_eq!(
            p.current.as_deref(),
            Some(c.as_path()),
            "into an open folder"
        );
        p.tree_arrow(Key::ArrowLeft, &c);
        assert_eq!(p.current.as_deref(), Some(b.as_path()), "up to its parent");
        p.tree_arrow(Key::ArrowLeft, &b);
        assert!(!p.expanded.contains(&b), "an open folder closes");
        p.tree_arrow(Key::ArrowRight, &b);
        assert!(p.expanded.contains(&b), "and opens");
        p.tree_arrow(Key::ArrowUp, &d);
        assert_eq!(p.current.as_deref(), Some(c.as_path()));
        p.tree_arrow(Key::ArrowLeft, &root);
        assert!(p.expanded.contains(&b), "the root stays as it is");
    }

    #[test]
    fn unique_names_count_up() {
        let dir = temp("unique");
        let first = unique(&dir, "NewScript", "luau");
        assert_eq!(first, dir.join("NewScript.luau"));
        let _ = std::fs::write(&first, "");
        assert_eq!(
            unique(&dir, "NewScript", "luau"),
            dir.join("NewScript 1.luau")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moving_renaming_and_duplicating_keep_metas_right() {
        let dir = temp("files");
        let sub = dir.join("Sub");
        let _ = std::fs::create_dir_all(&sub);
        let file = dir.join("Rock.png");
        let _ = std::fs::write(&file, "x");
        let _ = std::fs::write(meta_path(&file), "guid = \"abc\"");

        let Ok(moved) = move_asset(&file, &sub) else {
            unreachable!("it moves");
        };
        assert_eq!(moved, sub.join("Rock.png"));
        assert!(meta_path(&moved).is_file() && !meta_path(&file).exists());

        let Ok(renamed) = rename_asset(&moved, "Stone") else {
            unreachable!("it renames");
        };
        assert_eq!(renamed, sub.join("Stone.png"), "the extension stays");
        assert!(meta_path(&renamed).is_file());
        assert!(rename_asset(&renamed, "a/b").is_err());
        // A dot in the name is part of it; another asset's extension, or the file's own in
        // other letters, is the extension.
        for (name, file) in [
            ("Stone v1.2", "Stone v1.2.png"),
            ("Stone.idle", "Stone.idle.png"),
            ("Stone.", "Stone.png"),
            ("Stone.PNG", "Stone.PNG"),
            ("Stone.jpg", "Stone.jpg"),
            ("Stone", "Stone.png"),
        ] {
            let Ok(renamed) = rename_asset(&sub.join("Stone.png"), name) else {
                unreachable!("{name} renames");
            };
            assert_eq!(renamed, sub.join(file), "{name}");
            assert!(meta_path(&renamed).is_file(), "{name}");
            let back = rename_asset(&renamed, "Stone.png");
            assert_eq!(back.ok(), Some(sub.join("Stone.png")), "{name}");
        }

        let Ok(copy) = duplicate_asset(&renamed) else {
            unreachable!("it copies");
        };
        assert_eq!(copy, sub.join("Stone 1.png"));
        assert!(!meta_path(&copy).exists(), "a copy gets its own GUID");

        // A folder can't go into itself.
        assert!(move_asset(&sub, &sub.join("Inner")).is_err());
        let found = search(&dir, "stone");
        assert_eq!(found.len(), 2);

        let outside = temp("outside").join("Tree.png");
        let _ = std::fs::write(&outside, "y");
        let imported = import_files(&[outside], &dir);
        assert!(imported.is_ok_and(|v| v == vec![dir.join("Tree.png")]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Only a name's case changed: renamed (where file names don't tell case apart, the new
    /// name "exists" as the file itself), its .meta with it; another file's name is refused.
    #[test]
    fn names_change_case() {
        let dir = temp("case");
        let file = dir.join("rock.png");
        let _ = std::fs::write(&file, "x");
        let _ = std::fs::write(meta_path(&file), "guid = \"abc\"");
        let _ = std::fs::write(dir.join("Stone.png"), "y");
        let renamed = rename_asset(&file, "Rock");
        assert_eq!(
            renamed.as_deref().ok(),
            Some(dir.join("Rock.png").as_path())
        );
        let names: Vec<String> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"Rock.png".to_owned()), "{names:?}");
        assert!(names.contains(&"Rock.png.meta".to_owned()), "{names:?}");
        assert!(!names.contains(&"rock.png".to_owned()), "{names:?}");
        assert!(rename_asset(&dir.join("Rock.png"), "Stone").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
