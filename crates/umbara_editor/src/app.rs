//! The editor window: menus and tools on top, the
//! Hierarchy on the left, the Scene and Game views in the middle, the Inspector on the right
//! and the Project and Console panels below.
//!
//! The editor edits one scene at a time, saved as a `.uscene` file under `Assets/`. Every
//! change is undoable (see [`umbara_scene::history`]): what is about to change is noted before
//! it does, and once the pointer is up and no field is being typed in, what changed becomes an
//! action on the undo stack. Play mode runs the scene's Luau scripts on a copy that is thrown
//! away on Stop.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use egui::{Align, Layout, RichText, Ui, vec2};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use umbara_assets::{AssetCache, AssetDb, AssetKind};
use umbara_scene::components::{
    EntityId, MeshRef, MeshRenderer, PrefabLink, ScriptValue, Scripts, TextureRef, Transform,
};
use umbara_scene::history::History;
use umbara_scene::prefab::{self, Prefab};
use umbara_scene::registry::ComponentData;
use umbara_scene::tags::TagsAndLayers;
use umbara_scene::{Entity, Scene, SceneData};
use umbara_script::Runtime;

use crate::bake_state::{BakeKind, BakeProgress};
use crate::build_window::{self, BuildWindow};
use crate::console::{Console, Level};
use crate::hierarchy::{self, Hierarchy, Visibility};
use crate::home;
use crate::icons;
use crate::inspector::{self, ScriptFields};
use crate::preferences::{Preferences, PreferencesWindow};
use crate::project::Project;
use crate::project_browser::{self, ProjectBrowser};
use crate::selection::Selection;
use crate::shortcuts::Command;
use crate::theme::{self, ThemeKind, Tokens};
use crate::viewport::{
    self, Assets, EditorCamera, GameAspect, GameStats, Gpu, PivotMode, SceneView, Space, Tool,
    ViewAction, ViewOptions,
};
use crate::widgets;

/// Set by `main` when the window was closed maximized: it opens restored and is maximized once
/// it shows its first frame. Created maximized, winit shows the hidden window for an instant
/// (`ShowWindow(SW_MAXIMIZE)`) before anything is painted, a white flash on Windows.
pub static MAXIMIZE_WHEN_SHOWN: AtomicBool = AtomicBool::new(false);

/// The package the editor was opened with (`umbara path/to/Thing.umbarapkg`, as a
/// double-click in the system's file browser runs it): shown to be imported once a project
/// is open.
pub fn package_argument(args: &[String]) -> Option<PathBuf> {
    args.iter().skip(1).map(PathBuf::from).find(|p| {
        p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(umbara_assets::package::EXT))
    })
}

/// What survives a restart.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    theme: ThemeKind,
    recent: Vec<PathBuf>,
    camera: EditorCamera,
    tool: Tool,
    view: ViewOptions,
    maximize_on_play: bool,
    clear_on_play: bool,
    game_aspect: GameAspect,
    game_stats: bool,
    prefs: Preferences,
    update: crate::update::UpdateState,
}

/// The editor's areas, for maximizing one (Shift+Space) and the window shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Area {
    Hierarchy,
    Center,
    Inspector,
    Bottom,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Center {
    Scene,
    Game,
    /// An animator controller as a graph (while one is open).
    Animator,
    /// The packages imported into the project (Window > PKG Manager).
    Packages,
}

/// The tabs of the Inspector's panel.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Inspector,
    /// The open scene's sky, ambient light, reflections and fog (Window > Lighting).
    Lighting,
    /// How the scene's occlusion culling is baked (Window > Occlusion Culling).
    Occlusion,
    /// How the scene's navmesh is baked (Window > Navigation).
    Navigation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bottom {
    Project,
    Console,
    Profiler,
    Animation,
}

struct NewProject {
    name: String,
    location: PathBuf,
    error: Option<String>,
    /// The name field takes the keys when the dialog opens (its name selected, to type
    /// over), once.
    focused: bool,
}

/// The game running in the editor.
struct Playing {
    /// The scene before Play, put back on Stop.
    before: SceneData,
    name: String,
    runtime: Option<Runtime>,
    /// The graphics settings while playing: the project's, as scripts change them.
    graphics: umbara_scene::settings::GraphicsSettings,
    paused: bool,
    /// Run one frame, then pause.
    step: bool,
    last_reload: Instant,
    /// The game's sound, on the system's device; stopped with it.
    audio: umbara_audio::Audio,
    /// The interface: which button the pointer is over or holds.
    ui: umbara_runtime::ui::UiState,
    /// Scenes loading over several frames (`Scene.load_async`).
    loads: Vec<umbara_runtime::loading::SceneLoad>,
    /// The editor's undo history, put back on Stop: Play has one of its own, which goes
    /// with the game's changes.
    edit_history: History,
    /// The scripts' fields as the game last had them (entity, slot, field): what differs in
    /// the scene was edited in the Inspector (or undone) and goes to the game.
    script_fields: HashMap<(EntityId, usize, String), ScriptValue>,
    /// Frame generation in the Game view.
    fg: PlayFrameGen,
}

/// Frame generation while playing: the game moves on and is drawn one editor frame in
/// `multiplier`, the frames made between shown on the others (then the one drawn), evenly
/// apart.
#[derive(Default)]
struct PlayFrameGen {
    /// What the Game view shows this editor frame.
    now: Option<viewport::GameFrame>,
    /// What it shows on the next ones: the frames made, then the one drawn.
    next: std::collections::VecDeque<viewport::GameFrame>,
    choice: umbara_runtime::framegen::FrameGenChoice,
    /// The time the editor frames without the game moving on took (it goes on by as much),
    /// and the input they had (the next frame it sees has it too).
    skipped: f32,
    input: umbara_script::Input,
    /// The GPU's time for the last frame drawn (and the frames made from it): Auto's measure.
    gpu_ms: Option<f32>,
    /// How far apart the frames shown are kept: the GPU's time for a frame drawn shared out
    /// among those shown for it.
    period: Option<Duration>,
}

/// A project or scene being opened behind the loading window: read on the frame after the
/// window first shows, then (a scene) its prefab instances brought up to date once the models
/// they come from have imported, on the importer's threads, then what it shows asked for as
/// it's first drawn (its textures) imported too.
struct Loading {
    /// What the window says ("Opening Melbourne GP").
    title: String,
    step: LoadStep,
    /// The frame the window was first drawn in: what's slow starts on a later one (once it's
    /// on screen; a frame can be drawn in more than one pass).
    shown: Option<u64>,
}

enum LoadStep {
    Project(PathBuf),
    Scene(PathBuf),
    /// The scene read and shown: its instances wait for these models (of `total`).
    Models {
        path: PathBuf,
        used: Vec<String>,
        waiting: Vec<String>,
        total: usize,
    },
    /// The scene drawn behind the window: what it asks for as it's drawn (textures, models
    /// out of the instances) imports. Done once nothing has been importing for `quiet` frames
    /// in a row, or when asked not to wait (the rest imports while the scene is used).
    Assets {
        quiet: u32,
    },
}

/// Frames in a row with nothing importing that mean a scene drawn has all it asked for (it
/// asks as it's drawn: the frame after it's shown, and the one after a model arrives).
const LOADED_AFTER_QUIET_FRAMES: u32 = 3;

/// What waits for an answer about unsaved changes.
#[derive(Clone)]
enum Pending {
    OpenScene(PathBuf),
    /// Edit a prefab on its own (prefab mode).
    OpenPrefab(PathBuf),
    NewScene,
    CloseProject,
    OpenProject(PathBuf),
    Quit,
}

pub struct App {
    theme: ThemeKind,
    scene: Scene,
    selection: Selection,
    /// The active entity last revealed in the Hierarchy.
    revealed: Option<Entity>,
    /// Hidden and unpickable entities in the Scene view (the editor's, not the scene's).
    vis: Visibility,
    clipboard: Option<SceneData>,
    /// Copy Component's copy.
    component_clipboard: Option<ComponentData>,
    /// Inspector's lock: what it keeps showing whatever gets selected.
    inspector_lock: Option<Selection>,
    /// Prefabs read so far, and when their file changed.
    prefabs: HashMap<String, (Option<SystemTime>, Rc<Prefab>)>,
    /// In prefab mode: the scene to go back to.
    prefab_return: Option<PathBuf>,
    /// The area clicked last: where keys like F2 and Del go.
    focus: Area,
    /// Gamepads, from the first Play on.
    gamepads: Option<umbara_runtime::Gamepads>,
    project_settings: bool,
    settings_page: SettingsPage,
    /// The project or scene being opened, behind the loading window.
    loading: Option<Loading>,
    /// Window > Lighting opened its tab beside the Inspector (until it's closed).
    lighting_tab: bool,
    /// Window > Occlusion Culling opened its tab beside the Inspector.
    occlusion_tab: bool,
    /// Window > Navigation opened its tab beside the Inspector.
    navigation_tab: bool,
    /// Window > Profiler and Window > Animation opened their tabs beside the Project's.
    profiler_tab: bool,
    animation_tab: bool,
    /// Which tab the Inspector's panel shows.
    right_tab: RightTab,
    /// The asset the Inspector shows (picked in the Project panel), while no entity is.
    inspected_asset: Option<PathBuf>,
    /// The tag being typed in Project Settings > Tags and Layers.
    new_tag: String,
    input_editor: crate::input_editor::InputEditor,
    /// The shader graph editor window.
    graph_editor: crate::shader_graph::GraphEditor,
    /// The Shader Graph editor's sphere, and the graph and surface its material was made for.
    graph_preview: crate::preview::Preview,
    graph_preview_for: Option<(String, umbara_assets::SurfaceMode)>,
    script_graph: crate::script_graph::ScriptGraphEditor,
    /// The Animator tab: a controller's states and transitions as a graph.
    animator_graph: crate::animator_graph::AnimatorGraph,
    /// The PKG Manager tab (shown beside Game while open), and the package windows.
    packages_tab: bool,
    pkg_manager: crate::packages::PackageManager,
    pkg_export: crate::packages::ExportWindow,
    pkg_import: Option<crate::packages::ImportWindow>,
    /// The entity the Animator tab last followed (it shows the selected entity's
    /// controller); `Some(None)`: nothing selected then.
    animator_followed: Option<Option<Entity>>,
    /// Quick Open and the Command Palette.
    palette: crate::palette::Palette,
    /// The build running, if one is.
    build_job: Option<BuildJob>,
    /// The occlusion and navmesh bakes running (one of each at most).
    bake_jobs: Vec<BakeJob>,
    /// Window > Impostor Generator.
    impostor_window: crate::impostor::ImpostorWindow,
    /// Window > Occlusion Culling's tab.
    occlusion: crate::occlusion::OcclusionPanel,
    /// Window > Navigation's tab.
    navigation: crate::navigation::NavigationPanel,
    /// The bakes made since the editor started, to tell when the scene moved on.
    bakes: crate::bake_state::BakeState,
    /// Where web builds run (Build And Run): started by the first.
    web_server: Option<crate::web_server::WebServer>,
    /// What Quick Open searches while it's open, and for which assets and entities.
    quick_open_entries: Option<(u64, Vec<crate::palette::Entry<Found>>)>,
    /// What uses an asset: shown in a window (Find References), or before deleting it.
    references: Option<References>,
    /// Images' thumbnails in the Project panel: the file's stamp and the texture.
    thumb_images: HashMap<PathBuf, (u64, egui::TextureHandle)>,
    /// Images read only to make their thumbnails (not in the asset cache before): let go
    /// once made, unless something else took them meanwhile.
    thumb_reads: std::collections::HashSet<String>,
    /// Thumbnails that can't be made (models and prefabs with nothing to show): the file's
    /// stamp and the imports' generation then.
    thumb_never: HashMap<PathBuf, (u64, u64)>,
    /// What each model, prefab and material thumbnail shows (see [`thumb_version`]), with
    /// the file's stamp and the imports' generation it was worked out for.
    thumb_versions: HashMap<PathBuf, (u64, u64, u64)>,
    /// The graphics and physics settings as last read, with the text they were read from
    /// (the asset cache's copy: a new one when the file changes).
    graphics_read: Option<(Arc<String>, umbara_scene::settings::GraphicsSettings)>,
    physics_read: Option<(Arc<String>, umbara_scene::settings::PhysicsSettings)>,
    hierarchy: Hierarchy,
    scene_view: SceneView,
    tool: Tool,
    center: Center,
    bottom: Bottom,
    console: Console,
    profiler: crate::profiler::Profiler,
    browser: ProjectBrowser,
    project: Option<Project>,
    recent: Vec<PathBuf>,
    gpu_name: String,
    gpu: Option<Gpu>,
    db: AssetDb,
    cache: AssetCache,
    script_fields: ScriptFields,
    /// The open scene's file, and the history's version when it was saved (to know whether
    /// there are unsaved changes).
    scene_path: Option<PathBuf>,
    saved_version: u64,
    history: History,
    history_window: bool,
    /// Frames since the selection's states were last compared (see `record`).
    idle_frames: u32,
    build: BuildWindow,
    playing: Option<Playing>,
    pending: Option<Pending>,
    quitting: bool,
    new_project: Option<NewProject>,
    about: bool,
    title: String,
    /// Why the last project couldn't be opened, shown on the start page.
    home_error: Option<String>,
    /// The Hierarchy's width last frame: the Project panel's folder tree starts as wide.
    hierarchy_w: f32,
    /// Whether the project's assets changed outside the editor, found by a thread of its own
    /// (looking every frame, or every few seconds, on the editor's thread made it stutter).
    asset_watch: Option<crate::asset_watch::AssetWatch>,
    was_focused: bool,
    /// The area shown alone (Shift+Space), and where each area was last frame.
    maximized: Option<Area>,
    areas: Vec<(Area, egui::Rect)>,
    maximize_on_play: bool,
    /// Play maximized the Game view: Stop puts it back.
    unmaximize_on_stop: bool,
    game_aspect: GameAspect,
    prefs: Preferences,
    prefs_window: PreferencesWindow,
    /// What GitHub said about the latest release, and the check under way.
    update: crate::update::UpdateState,
    update_rx: Option<std::sync::mpsc::Receiver<Result<crate::update::Release, String>>>,
    /// The scripts' debugger, listening for Visual Studio Code on its port since the first
    /// Play that wanted it.
    debugger: Option<(Option<umbara_script::Debugger>, u16)>,
    /// The Stats overlay, and what it shows.
    game_stats: Option<GameStats>,
    /// Whether the game gets the keyboard and the mouse: from Play or a click on the Game
    /// view until a click anywhere else.
    game_focus: bool,
    /// The pointer as the game has it (locked by its scripts while it has the focus).
    game_cursor: umbara_script::Cursor,
    /// Where the game showed last frame.
    game_rect: Option<egui::Rect>,
    /// The Animation window: the selected entity's clip on a timeline.
    timeline: crate::timeline::Timeline,
    /// When the last frame started (the frame rate limit).
    last_frame: Instant,
    /// `UMBARA_PLAY_FPS`: when counting began (once settled) and the frames played.
    fps_check: Option<(Option<Instant>, u32)>,
    /// The Game view's size in pixels (what the game draws at).
    game_px: [u32; 2],
    /// The Game view shows the lines scripts draw (`Debug`).
    game_gizmos: bool,
    /// The asset preview under the Inspector.
    preview: crate::preview::Preview,
    /// The screenshot's scale over the Game view's size.
    shot_scale: f32,
    /// The Game view's volume (0 to 1), times what the game asks for.
    game_volume: f32,
    /// Save… was clicked: take the screenshot once the Game view has drawn.
    shot_requested: bool,
    /// A package to show for importing as soon as a project is open (the one the editor was
    /// opened with).
    pending_package: Option<PathBuf>,
    /// AI agents connected to the editor (Preferences > External Tools > AI Agents).
    agents: agents::Agents,
}

/// The sections of Edit > Project Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsPage {
    Graphics,
    Physics,
    Input,
    TagsAndLayers,
}

/// Project Settings > Tags and Layers: the project's tags (added and removed) and the names
/// of layers 8–31. Returns whether anything changed.
fn tags_and_layers_ui(
    ui: &mut Ui,
    tl: &mut TagsAndLayers,
    new_tag: &mut String,
    t: &Tokens,
) -> bool {
    let mut changed = false;
    egui::ScrollArea::vertical()
        .id_salt("tags-layers")
        .max_height(400.0)
        .show(ui, |ui| {
            ui.label(RichText::new("Tags").font(theme::semibold(14.0)));
            ui.label(
                RichText::new("Scripts find entities by tag: Scene.find_with_tag(\"Player\").")
                    .size(11.5)
                    .color(t.text_faint),
            );
            ui.add_space(4.0);
            for tag in umbara_scene::tags::BUILT_IN_TAGS {
                ui.label(RichText::new(tag).color(t.text_dim));
            }
            let mut remove = None;
            for (i, tag) in tl.tags.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(tag);
                    if icons::small_button(ui, "x", "Remove the tag").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                tl.tags.remove(i);
                changed = true;
            }
            ui.horizontal(|ui| {
                let r = ui.add(
                    widgets::text_field(new_tag)
                        .hint_text("New tag")
                        .desired_width(200.0),
                );
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Add").clicked() || enter) && tl.add_tag(new_tag) {
                    new_tag.clear();
                    changed = true;
                }
            });
            ui.add_space(14.0);
            ui.label(RichText::new("Layers").font(theme::semibold(14.0)));
            ui.label(
                RichText::new("Layers 0–7 are the engine's; name 8–31 as the game needs.")
                    .size(11.5)
                    .color(t.text_faint),
            );
            ui.add_space(4.0);
            egui::Grid::new("layers")
                .num_columns(2)
                .spacing(vec2(12.0, 4.0))
                .show(ui, |ui| {
                    for i in 0..tl.layers.len() {
                        let builtin = i < umbara_scene::tags::FIRST_USER_LAYER;
                        let label = if builtin {
                            format!("Built-in Layer {i}")
                        } else {
                            format!("User Layer {i}")
                        };
                        ui.label(RichText::new(label).color(t.text_dim));
                        if builtin {
                            ui.label(&tl.layers[i]);
                        } else {
                            changed |= ui
                                .add(widgets::text_field(&mut tl.layers[i]).desired_width(240.0))
                                .changed();
                        }
                        ui.end_row();
                    }
                });
        });
    changed
}

const RECENT_MAX: usize = 12;
/// What bakes and Apply to Prefab say while the game runs (what it changed doesn't stay).
const PLAYING_BAKE: &str = "Stop the game before baking: what Play changes doesn't stay";
const PLAYING_APPLY: &str =
    "Stop the game before applying to the prefab: what Play changes doesn't stay";
const HIERARCHY_W: f32 = 270.0;
/// The Inspector's width until the user resizes it.
const INSPECTOR_W: f32 = 495.0;
const REFRESH_EVERY: Duration = Duration::from_secs(2);

fn key_name(k: egui::Key) -> String {
    k.name().to_lowercase()
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let saved: Saved = cc
            .storage
            .and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_default();
        theme::install_fonts(&cc.egui_ctx, saved.prefs.font);
        theme::apply(&cc.egui_ctx, Tokens::for_kind(saved.theme));
        cc.egui_ctx.set_zoom_factor(saved.prefs.interface_scale());

        let gpu_name = cc
            .wgpu_render_state
            .as_ref()
            .map_or_else(|| "No GPU".to_owned(), crate::gpu::describe);
        let mut console = Console::default();
        console.clear_on_play = saved.clear_on_play;
        console.info(format!(
            "Umbara {} · drawing with {gpu_name}",
            env!("CARGO_PKG_VERSION")
        ));
        let scene = Scene::default_3d("Untitled");
        let mut app = App {
            theme: saved.theme,
            scene,
            selection: Selection::default(),
            revealed: None,
            vis: Visibility::default(),
            clipboard: None,
            component_clipboard: None,
            inspector_lock: None,
            prefabs: HashMap::new(),
            prefab_return: None,
            focus: Area::Center,
            gamepads: None,
            project_settings: false,
            settings_page: SettingsPage::Graphics,
            loading: None,
            lighting_tab: false,
            occlusion_tab: false,
            navigation_tab: false,
            profiler_tab: false,
            animation_tab: false,
            right_tab: RightTab::Inspector,
            inspected_asset: None,
            new_tag: String::new(),
            input_editor: crate::input_editor::InputEditor::default(),
            graph_editor: crate::shader_graph::GraphEditor::default(),
            graph_preview: crate::preview::Preview::for_graph(),
            graph_preview_for: None,
            script_graph: crate::script_graph::ScriptGraphEditor::default(),
            animator_graph: crate::animator_graph::AnimatorGraph::default(),
            // Open beside Game from the start (closable).
            packages_tab: true,
            pkg_manager: Default::default(),
            pkg_export: Default::default(),
            pkg_import: None,
            animator_followed: None,
            palette: crate::palette::Palette::default(),
            build_job: None,
            bake_jobs: Vec::new(),
            impostor_window: Default::default(),
            occlusion: Default::default(),
            navigation: Default::default(),
            bakes: Default::default(),
            web_server: None,
            quick_open_entries: None,
            references: None,
            thumb_images: HashMap::new(),
            thumb_reads: std::collections::HashSet::new(),
            thumb_never: HashMap::new(),
            thumb_versions: HashMap::new(),
            graphics_read: None,
            physics_read: None,
            hierarchy: Hierarchy::default(),
            scene_view: SceneView::new(saved.camera, saved.view),
            tool: saved.tool,
            center: Center::Scene,
            bottom: Bottom::Project,
            console,
            profiler: Default::default(),
            browser: ProjectBrowser::default(),
            project: None,
            recent: saved.recent,
            gpu_name,
            gpu: cc.wgpu_render_state.as_ref().map(Gpu::new),
            db: AssetDb::default(),
            cache: AssetCache::default(),
            script_fields: ScriptFields::default(),
            scene_path: None,
            saved_version: 0,
            history: History::default(),
            history_window: false,
            idle_frames: 0,
            build: BuildWindow::default(),
            playing: None,
            pending: None,
            quitting: false,
            new_project: None,
            about: false,
            title: String::new(),
            home_error: None,
            hierarchy_w: HIERARCHY_W,
            asset_watch: None,
            was_focused: true,
            maximized: None,
            areas: Vec::new(),
            maximize_on_play: saved.maximize_on_play,
            unmaximize_on_stop: false,
            game_aspect: saved.game_aspect,
            prefs: saved.prefs.clone(),
            prefs_window: PreferencesWindow::default(),
            update: saved.update.clone(),
            update_rx: None,
            debugger: None,
            game_stats: saved.game_stats.then(GameStats::default),
            game_focus: false,
            game_cursor: umbara_script::Cursor::default(),
            game_rect: None,
            timeline: crate::timeline::Timeline::default(),
            last_frame: Instant::now(),
            game_px: [0, 0],
            game_gizmos: true,
            preview: crate::preview::Preview::default(),
            fps_check: None,
            shot_scale: 1.0,
            game_volume: 1.0,
            shot_requested: false,
            pending_package: package_argument(&std::env::args().collect::<Vec<_>>()),
            agents: agents::Agents::default(),
        };
        // `UMBARA_PLAY_FPS=<project>`: open it, play for three seconds, print the frames a
        // second and quit (a check of the editor's frame pacing).
        if let Ok(project) = std::env::var("UMBARA_PLAY_FPS") {
            app.open_project(Path::new(&project));
            app.fps_check = Some((None, 0));
        }
        // A newer release? Asked in the background. Not without storage (tests): there'd be
        // nowhere to keep the answer.
        if cc.storage.is_some() && app.prefs.check_updates && app.update.due(crate::update::now()) {
            let (tx, rx) = std::sync::mpsc::channel();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(crate::update::latest());
                ctx.request_repaint();
            });
            app.update_rx = Some(rx);
        }
        app
    }

    /// Takes `version` (its page at `url`) as the latest release, as if GitHub had just
    /// named it (what the e2e tests show the pill with).
    pub fn learn_release(&mut self, version: &str, url: &str) {
        let release = crate::update::Release {
            version: version.to_owned(),
            url: url.to_owned(),
        };
        self.update.record(crate::update::now(), Ok(release));
    }

    /// GitHub's answer about the latest release, once it's in.
    fn poll_update(&mut self) {
        let Some(rx) = &self.update_rx else { return };
        let Ok(answer) = rx.try_recv() else { return };
        self.update_rx = None;
        self.update.record(crate::update::now(), answer);
    }

    /// The pill at the right of the play bar while a newer release is out: its menu opens
    /// the release's page or skips that version.
    fn update_pill(&mut self, ui: &mut Ui) {
        if !self.prefs.check_updates {
            return;
        }
        let current = crate::update::CURRENT;
        let Some(release) = self.update.available(current).cloned() else {
            return;
        };
        let t = Tokens::get(ui.ctx());
        let pill = ui
            .add(
                egui::Button::new(
                    RichText::new(format!("v{} available", release.version))
                        .color(t.accent_text)
                        .size(11.5),
                )
                .fill(t.accent)
                .corner_radius(10.0),
            )
            .on_hover_text("A newer Umbara is out");
        egui::Popup::menu(&pill)
            .style(theme::menu_style)
            .show(|ui| {
                // Menus have no side margin (their buttons pad themselves): the text gets the
                // buttons' own.
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 16,
                        top: 4,
                        bottom: 6,
                    })
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Umbara {} is out (you have {current}).",
                                release.version
                            ))
                            .color(t.text_dim),
                        );
                    });
                if ui.button("Open the Release Page").clicked() {
                    let _ = open::that_detached(&release.url);
                }
                if ui.button("Skip This Version").clicked() {
                    self.update.skip();
                }
            });
    }

    /// `UMBARA_PLAY_FPS`: plays, counts frames for three seconds (after sixty to settle: the
    /// first frames load what the game shows), prints the rate and where the time went (the
    /// Profiler records meanwhile), quits.
    fn fps_check(&mut self, ctx: &egui::Context) {
        const SETTLE: u32 = 60;
        let Some((start, frames)) = &mut self.fps_check else {
            return;
        };
        ctx.request_repaint();
        if self.playing.is_none() {
            self.play();
            return;
        }
        *frames += 1;
        if *frames <= SETTLE {
            if *frames == SETTLE {
                *start = Some(Instant::now());
                self.profiler.reset();
            }
            return;
        }
        let Some(started) = *start else {
            return;
        };
        let secs = started.elapsed().as_secs_f64();
        if secs >= 3.0 {
            let rate = f64::from(*frames - SETTLE) / secs;
            let vsync = self.playing.as_ref().is_some_and(|p| p.graphics.vsync);
            eprintln!(
                "play fps: {rate:.0} (vsync {vsync}, frame rate limit {})",
                self.prefs.frame_rate_limit
            );
            eprint!("{}", self.profiler.summary());
            self.fps_check = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    // ---- Projects ----

    /// Opens the project in `root`, and its last scene. On failure the start page (or, with a
    /// project open, the console) says why.
    /// Opens the project at `root`, and its last scene, at once (as tests and tools need; the
    /// editor's own Open shows the loading window while it's slow).
    pub fn open_project(&mut self, root: &Path) {
        match self.open_project_files(root) {
            Some(Some(path)) => self.load_scene(&path),
            Some(None) => self.new_scene(),
            None => {}
        }
    }

    /// Opens the project at `root` behind the loading window: its scene's instances are
    /// brought up to date once the models they come from have imported.
    pub fn start_opening_project(&mut self, root: &Path) {
        let name = root.file_name().map_or_else(
            || root.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        self.loading = Some(Loading {
            title: format!("Opening {name}"),
            step: LoadStep::Project(root.to_owned()),
            shown: None,
        });
    }

    /// Opens the scene at `path` behind the loading window.
    fn start_opening_scene(&mut self, path: &Path) {
        self.loading = Some(Loading {
            title: format!("Opening {}", Self::scene_name(path)),
            step: LoadStep::Scene(path.to_owned()),
            shown: None,
        });
    }

    /// Whether a project or scene is being opened (the loading window shows).
    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Whether models or textures are importing in the background.
    pub fn is_importing(&self) -> bool {
        self.cache.import_progress().is_some()
    }

    /// The next step of what's being opened, once the loading window has shown.
    fn advance_loading(&mut self, ctx: &egui::Context) {
        let Some(loading) = self.loading.take() else {
            return;
        };
        ctx.request_repaint();
        if loading
            .shown
            .is_none_or(|frame| frame >= ctx.cumulative_frame_nr())
        {
            self.loading = Some(loading);
            return;
        }
        let Loading { title, step, .. } = loading;
        match step {
            LoadStep::Project(root) => match self.open_project_files(&root) {
                Some(Some(path)) => self.read_scene_then_models(&path, title),
                Some(None) => self.new_scene(),
                None => {}
            },
            LoadStep::Scene(path) => self.read_scene_then_models(&path, title),
            LoadStep::Models {
                path,
                used,
                mut waiting,
                total,
            } => {
                waiting.retain(|g| !self.cache.has_model(g));
                // Done, or nothing left importing (what's missing is read at once).
                if waiting.is_empty() || self.cache.import_progress().is_none() {
                    self.finish_scene(&path, &used);
                    self.wait_for_assets(title);
                } else {
                    self.loading = Some(Loading {
                        title,
                        step: LoadStep::Models {
                            path,
                            used,
                            waiting,
                            total,
                        },
                        shown: Some(0),
                    });
                }
            }
            LoadStep::Assets { quiet } => {
                let quiet = if self.cache.import_progress().is_some() {
                    0
                } else {
                    quiet + 1
                };
                if quiet < LOADED_AFTER_QUIET_FRAMES {
                    self.loading = Some(Loading {
                        title,
                        step: LoadStep::Assets { quiet },
                        shown: Some(0),
                    });
                }
            }
        }
    }

    /// The loading window stays while what the scene asks for as it's first drawn imports.
    fn wait_for_assets(&mut self, title: String) {
        self.loading = Some(Loading {
            title,
            step: LoadStep::Assets { quiet: 0 },
            shown: Some(0),
        });
    }

    /// Reads the scene and shows it; its instances are brought up to date now if the models
    /// they come from are in, or once they've imported (the loading window says `title`).
    fn read_scene_then_models(&mut self, path: &Path, title: String) {
        let Some(used) = self.read_scene(path) else {
            return;
        };
        let waiting: Vec<String> = used
            .iter()
            .filter(|g| {
                self.db
                    .path(g)
                    .is_some_and(|p| AssetKind::of(p) == AssetKind::Model)
            })
            .filter(|g| self.cache.model_for_drawing(&self.db, g).is_none())
            .cloned()
            .collect();
        if waiting.is_empty() {
            self.finish_scene(path, &used);
            self.wait_for_assets(title);
            return;
        }
        let total = waiting.len();
        self.loading = Some(Loading {
            title,
            step: LoadStep::Models {
                path: path.to_owned(),
                used,
                waiting,
                total,
            },
            shown: Some(0),
        });
    }

    /// The loading window: what's being opened and a bar going across, over and over, above
    /// everything (which can't be used meanwhile).
    fn loading_window(&mut self, ctx: &egui::Context) {
        let Some(loading) = &mut self.loading else {
            return;
        };
        loading.shown.get_or_insert(ctx.cumulative_frame_nr());
        let t = Tokens::get(ctx);
        let detail = match &loading.step {
            LoadStep::Models { waiting, total, .. } => {
                format!("Importing models: {} of {total}", total - waiting.len())
            }
            LoadStep::Assets { .. } => match self.cache.import_progress() {
                Some((done, total)) => format!("Importing textures and models: {done} of {total}"),
                None => "Drawing the scene".to_owned(),
            },
            _ => "Reading its files".to_owned(),
        };
        let waiting_for_assets = matches!(loading.step, LoadStep::Assets { .. });
        let mut let_go = false;
        egui::Modal::new(egui::Id::new(LOADING_WINDOW))
            .frame(theme::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new(&loading.title).font(theme::semibold(14.0)));
                ui.add_space(12.0);
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 6.0), egui::Sense::hover());
                let p = ui.painter();
                p.rect_filled(rect, 3.0, t.field);
                // A third of the bar, sweeping from left to right every 1.4 s.
                let phase = (ui.input(|i| i.time) / 1.4).fract() as f32;
                let w = rect.width() * 0.3;
                let x = rect.left() - w + phase * (rect.width() + w);
                let part = egui::Rect::from_min_max(
                    egui::pos2(x.max(rect.left()), rect.top()),
                    egui::pos2((x + w).min(rect.right()), rect.bottom()),
                );
                if part.width() > 0.0 {
                    p.rect_filled(part, 3.0, t.accent);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(detail).size(11.5).color(t.text_faint));
                    if waiting_for_assets {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let_go = ui
                                .add(
                                    egui::Label::new(
                                        RichText::new("Don't wait").size(11.5).color(t.accent),
                                    )
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_text(
                                    "Use the scene now: what's left imports meanwhile (the                                      status bar shows it)",
                                )
                                .clicked();
                        });
                    }
                });
            });
        if let_go {
            self.loading = None;
        }
        ctx.request_repaint();
    }

    /// Opens the project at `root`: its files, settings and assets. The scene to open then
    /// (`None`: a new one); `None` if it couldn't be opened.
    fn open_project_files(&mut self, root: &Path) -> Option<Option<PathBuf>> {
        match Project::open(root) {
            Ok(mut project) => {
                self.stop();
                self.forget_project_state();
                self.home_error = None;
                self.console.info(format!(
                    "Opened project {} ({})",
                    project.name,
                    project.root.display()
                ));
                // Its version against this editor's.
                let ours = env!("CARGO_PKG_VERSION");
                match project.bring_up_to_date() {
                    Ok(crate::project::VersionCheck::Current) => {}
                    Ok(crate::project::VersionCheck::Updated(v)) => self.console.info(format!(
                        "{} was last opened with Umbara {v}: now with {ours}",
                        project.name
                    )),
                    Ok(crate::project::VersionCheck::Newer(v)) => self.console.warn(format!(
                        "{} was last opened with a newer Umbara ({v}) than this one ({ours}): \
                         what it added may not open here, and saving can lose it",
                        project.name
                    )),
                    Err(e) => self.console.warn(format!("umbara.toml: {e}")),
                }
                self.recent.retain(|p| p != root);
                self.recent.insert(0, root.to_owned());
                self.recent.truncate(RECENT_MAX);
                self.browser.reset();
                let (mut db, r) = AssetDb::open(&project.assets());
                db.set_import_cache(Some(
                    project.root.join(crate::project::LIBRARY).join("Imported"),
                ));
                for e in r.errors {
                    self.console.error(e);
                }
                for w in r.warnings {
                    self.console.warn(w);
                }
                for w in &project.warnings {
                    self.console.warn(format!("umbara.toml: {w}"));
                }
                self.db = db;
                self.asset_watch = Some(crate::asset_watch::AssetWatch::start(
                    self.db.root().to_owned(),
                    REFRESH_EVERY,
                ));
                self.cache = AssetCache::default();
                // Models and images for drawing import on other threads: a large project
                // opens at once and fills in as they arrive.
                let threads = std::thread::available_parallelism()
                    .map_or(2, |n| n.get().saturating_sub(1))
                    .clamp(1, 8);
                self.cache.import_in_background(threads);
                self.check_shaders(None);
                self.script_fields = ScriptFields::default();
                let mut project = project;
                // Its settings assets: made in Assets/Settings when missing (and from an
                // older umbara.toml's settings).
                match project.ensure_settings(&self.db) {
                    Ok(true) => {
                        let r = self.db.refresh();
                        for e in r.errors {
                            self.console.error(e);
                        }
                    }
                    Ok(false) => {}
                    Err(e) => self.console.error(e),
                }
                let last = project.last_scene();
                self.project = Some(project);
                self.bottom = Bottom::Project;
                // Its packages, not the last project's.
                self.pkg_manager.reload();
                Some(last)
            }
            Err(e) => {
                if self.project.is_some() {
                    self.console.error(e);
                    self.bottom = Bottom::Console;
                } else {
                    self.home_error = Some(e);
                }
                None
            }
        }
    }

    // ---- For tests and tools ----

    /// The open scene.
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Looks at `Assets/` again (as on regaining the focus); `path`'s GUID then.
    pub fn import(&mut self, path: &Path) -> Option<String> {
        self.refresh_assets();
        self.db.guid(path).map(str::to_owned)
    }

    /// The open project's folder.
    pub fn project_root(&self) -> Option<PathBuf> {
        self.project.as_ref().map(|p| p.root.clone())
    }

    /// The undo history.
    pub fn history(&self) -> &History {
        &self.history
    }

    /// The open scene, to change as a panel would (the history notes the selection's changes).
    pub fn scene_mut(&mut self) -> &mut Scene {
        // Changed from outside the panels' input: compared when this frame ends.
        self.idle_frames = u32::MAX / 2;
        &mut self.scene
    }

    /// Makes a prefab of the first entity named `name`, in `Assets/`. Returns its file.
    pub fn make_prefab(&mut self, name: &str) -> Option<PathBuf> {
        let e = self.scene.find(name)?;
        let dir = self.project.as_ref()?.assets();
        let id = self.scene.id(e);
        self.create_prefabs(&dir, &[id]);
        self.db
            .path(
                &self
                    .scene
                    .get::<umbara_scene::components::PrefabLink>(e)?
                    .prefab
                    .0,
            )
            .map(Path::to_owned)
    }

    /// An asset dropped on the first entity named `name` (as on its row, or on it in the
    /// Scene view).
    pub fn drop_asset_on(&mut self, path: &Path, name: &str) {
        let on = self.scene.find(name);
        self.drop_asset(path, Vec3::ZERO, Vec3::Y, on, None);
    }

    /// An asset dropped on the Scene view, where the camera looks.
    pub fn add_asset(&mut self, path: &Path) {
        let at = self.scene_view.camera.pivot;
        self.drop_asset(path, at, Vec3::Y, None, None);
    }

    /// A prefab's Create Prefab Variant.
    pub fn make_variant(&mut self, prefab: &Path) {
        self.create_variant(prefab);
    }

    /// Opens a prefab in prefab mode.
    pub fn open_prefab(&mut self, prefab: &Path) {
        self.open_prefab_mode(prefab);
    }

    /// Apply All on the instance whose top is the first entity named `name`.
    pub fn apply_instance(&mut self, name: &str) {
        if let Some(e) = self.scene.find(name) {
            self.apply_prefab(e);
        }
    }

    /// Looks at `Assets/` again, as coming back to the window does.
    pub fn refresh(&mut self) {
        self.refresh_assets();
    }

    /// The asset the Inspector shows (when no entity is selected).
    pub fn inspected_asset(&self) -> Option<&Path> {
        self.inspected_asset.as_deref()
    }

    /// The editor's layout as it first is: the panels at their first sizes, the Scene,
    /// Project and Inspector tabs shown (those Window opens closed), nothing maximized,
    /// floating windows back in place (Preferences > General > Reset Layout).
    pub fn reset_layout(&mut self, ctx: &egui::Context) {
        for id in ["inspector-panel", "project", "hierarchy"] {
            ctx.data_mut(|d| d.remove::<egui::PanelState>(egui::Id::new(id)));
        }
        ctx.memory_mut(egui::Memory::reset_areas);
        self.maximized = None;
        self.center = Center::Scene;
        self.bottom = Bottom::Project;
        self.right_tab = RightTab::Inspector;
        self.lighting_tab = false;
        self.occlusion_tab = false;
        self.occlusion.visualize = true;
        self.navigation_tab = false;
        self.profiler_tab = false;
        self.animation_tab = false;
        self.console.info("Layout reset");
        ctx.request_repaint();
    }

    /// Where the Inspector was drawn last frame (for tests: whether it keeps its size).
    pub fn inspector_rect(&self) -> Option<egui::Rect> {
        self.areas
            .iter()
            .find(|(a, _)| *a == Area::Inspector)
            .map(|(_, r)| *r)
    }

    /// Selects the first entity named `name`, as a click in the Hierarchy does.
    pub fn select(&mut self, name: &str) -> bool {
        self.selection.set(self.scene.find(name));
        !self.selection.is_empty()
    }

    /// Selects `e`.
    pub fn selection_set(&mut self, e: Entity) {
        self.selection.set(Some(e));
    }

    /// Adds the first entity named `name` to the selection, as a Ctrl+click does.
    pub fn select_also(&mut self, name: &str) -> bool {
        match self.scene.find(name) {
            Some(e) => {
                self.selection.add(e);
                true
            }
            None => false,
        }
    }

    /// The active entity's name.
    pub fn selected_name(&self) -> Option<String> {
        self.selection.primary().map(|e| self.scene.name(e))
    }

    /// The names of the selected entities, in hierarchy order.
    pub fn selected_names(&self) -> Vec<String> {
        self.scene
            .walk()
            .into_iter()
            .filter(|&e| self.selection.contains(e))
            .map(|e| self.scene.name(e))
            .collect()
    }

    /// Whether the Scene view hides `name` (H, Shift+H).
    /// Where a point of the world shows in the Scene view (for tests driving it).
    pub fn scene_view_point(&self, world: glam::Vec3) -> Option<egui::Pos2> {
        self.scene_view.screen_point(world)
    }

    /// The Scene view's camera.
    pub fn scene_view_camera(&self) -> crate::viewport::EditorCamera {
        self.scene_view.camera
    }

    /// Where the Scene view was drawn last.
    pub fn scene_view_rect(&self) -> Option<egui::Rect> {
        self.scene_view.rect
    }

    /// The tabs shown in the middle and at the bottom ("Scene", "Console"…).
    pub fn shown_tabs(&self) -> (&'static str, &'static str) {
        let center = match self.center {
            Center::Scene => "Scene",
            Center::Game => "Game",
            Center::Animator => "Animator",
            Center::Packages => "PKG Manager",
        };
        let bottom = match self.bottom {
            Bottom::Project => "Project",
            Bottom::Console => "Console",
            Bottom::Profiler => "Profiler",
            Bottom::Animation => "Animation",
        };
        (center, bottom)
    }

    /// Whether the Scene view is in 2D mode.
    pub fn scene_view_is_2d(&self) -> bool {
        self.scene_view.camera.two_d
    }

    /// The Scene view's camera: what it looks at, and from how far.
    pub fn scene_view_pivot(&self) -> (glam::Vec3, f32) {
        (
            self.scene_view.camera.pivot,
            self.scene_view.camera.distance,
        )
    }

    pub fn is_hidden_in_scene_view(&self, name: &str) -> bool {
        self.scene
            .find(name)
            .is_some_and(|e| self.vis.is_hidden(&self.scene, e))
    }

    pub fn view_options(&self) -> ViewOptions {
        self.scene_view.options
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// Whether the open scene has changes that aren't saved.
    pub fn has_unsaved_changes(&self) -> bool {
        self.dirty()
    }

    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }

    /// Back to the start page.
    pub fn close_project(&mut self) {
        self.stop();
        self.forget_project_state();
        if let Some(p) = self.project.take() {
            self.console.info(format!("Closed project {}", p.name));
        }
        self.selection.clear();
        self.vis = Visibility::default();
        self.browser.reset();
        self.db = AssetDb::default();
        self.asset_watch = None;
        self.cache = AssetCache::default();
    }

    fn pick_project(&mut self) {
        if let Some(dir) = rfd::FileDialog::new()
            .set_title("Open an Umbara project")
            .pick_folder()
        {
            self.guard(Pending::OpenProject(dir));
        }
    }

    fn start_new_project(&mut self) {
        let location = crate::project::default_projects_dir();
        self.new_project = Some(NewProject {
            name: "My Game".to_owned(),
            location,
            error: None,
            focused: false,
        });
    }

    /// Looks at `Assets/` again: new files get their `.meta`, changed ones are read again.
    fn refresh_assets(&mut self) {
        self.refresh_assets_now(true);
    }

    /// [`Self::refresh_assets`]; the Project panel reads its folders again when `browser`, or
    /// when the assets changed.
    fn refresh_assets_now(&mut self, browser: bool) {
        if self.project.is_none() {
            return;
        }
        let revision = self.db.revision();
        let r = self.db.refresh();
        let browser = browser || self.db.revision() != revision;
        self.cache.invalidate(&r.changed);
        // Terrains whose files changed (outside the editor) are read again.
        for g in &r.changed {
            if self
                .db
                .get(g)
                .is_some_and(|a| a.kind == AssetKind::TerrainData)
            {
                umbara_scene::terrain::forget(g);
            }
        }
        // Models read from a changed file (a glTF's buffer or texture) are imported again.
        let paths: Vec<PathBuf> = r
            .changed
            .iter()
            .filter_map(|g| self.db.path(g).map(Path::to_owned))
            .collect();
        self.cache.invalidate_sources(&paths);
        for e in r.errors {
            self.console.error(e);
        }
        for w in r.warnings {
            self.console.warn(w);
        }
        // Edited shaders: checked now (their materials draw them from the next frame).
        self.check_shaders(Some(&r.changed));
        if browser {
            self.browser.refresh();
        }
        // Edited prefabs and models reach their instances here (not while playing: Stop
        // would undo it).
        let prefabs: Vec<String> = r
            .changed
            .iter()
            .filter(|g| {
                self.db
                    .get(g)
                    .is_some_and(|a| matches!(a.kind, AssetKind::Prefab | AssetKind::Model))
            })
            .cloned()
            .collect();
        if !prefabs.is_empty() && self.playing.is_none() {
            let mut prefabs = prefabs;
            prefabs.extend(self.update_dependents(&prefabs));
            self.sync_instances(&prefabs, true);
        }
    }

    /// Says in the console what's wrong with the project's shaders (`only`: those of them,
    /// else all), as `path:line: message` (double-click to edit), and that edited ones compile.
    fn check_shaders(&mut self, only: Option<&[String]>) {
        let shaders: Vec<(String, PathBuf)> = self
            .db
            .all()
            .iter()
            .filter(|a| matches!(a.kind, AssetKind::Shader | AssetKind::ShaderGraph))
            .filter(|a| only.is_none_or(|o| o.contains(&a.guid)))
            .map(|a| (a.guid.clone(), a.path.clone()))
            .collect();
        for (guid, path) in shaders {
            let rel = path
                .strip_prefix(self.db.root())
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let result = self
                .cache
                .shader(&self.db, &guid)
                .and_then(|d| umbara_render::custom::check_cached(&d));
            match result {
                Err(e) if e.line > 0 => {
                    self.console
                        .error(format!("{rel}:{}: {}", e.line, e.message));
                }
                Err(e) => self.console.error(format!("{rel}: {}", e.message)),
                Ok(()) if only.is_some() => self.console.info(format!("{rel} compiles")),
                Ok(()) => {}
            }
        }
    }

    /// The prefabs that hold instances of `changed` (nested prefabs, variants), brought up to
    /// date in their files, and those that hold them in turn. Returns the ones written.
    fn update_dependents(&mut self, changed: &[String]) -> Vec<String> {
        let all: Vec<String> = self
            .db
            .of_kind(AssetKind::Prefab)
            .map(|a| a.guid.clone())
            .collect();
        let mut written: Vec<String> = Vec::new();
        let mut todo: Vec<String> = changed.to_vec();
        let mut rounds = 0;
        while let Some(inner) = todo.pop() {
            // A loop of prefabs (which shouldn't exist) can't go on forever.
            rounds += 1;
            if rounds > 256 {
                break;
            }
            let Some(inner_p) = self.load_prefab(&inner) else {
                continue;
            };
            for g in &all {
                if *g == inner {
                    continue;
                }
                let Some(outer) = self.load_prefab(g) else {
                    continue;
                };
                if !prefab::nested(&outer.data).contains(&inner) {
                    continue;
                }
                let Some(data) = prefab::sync_nested(&outer.data, &inner_p) else {
                    continue;
                };
                if self.write_prefab(g, data) {
                    if !written.contains(g) {
                        written.push(g.clone());
                    }
                    todo.push(g.clone());
                }
            }
        }
        written
    }

    /// Writes a prefab's file and keeps it loaded as written.
    fn write_prefab(&mut self, guid: &str, data: SceneData) -> bool {
        let Some(path) = self.prefab_path(guid) else {
            return false;
        };
        match umbara_scene::data_to_ron(&data)
            .and_then(|t| umbara_assets::write_atomic(&path, t).map_err(|e| e.to_string()))
        {
            Ok(()) => {
                let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                self.prefabs.insert(
                    guid.to_owned(),
                    (modified, Rc::new(Prefab::new(guid.to_owned(), data))),
                );
                true
            }
            Err(e) => {
                self.console.error(format!("{}: {e}", path.display()));
                false
            }
        }
    }

    /// A prefab's Create Prefab Variant: "<Name> Variant.uprefab" next to it, following it.
    fn create_variant(&mut self, path: &Path) {
        let Some(guid) = self.db.guid(path).map(str::to_owned) else {
            return;
        };
        let Some(base) = self.load_prefab(&guid) else {
            return;
        };
        let data = prefab::variant(&base);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dir = path.parent().map(Path::to_owned).unwrap_or_default();
        let out = project_browser::unique(&dir, &format!("{stem} Variant"), "uprefab");
        match umbara_scene::data_to_ron(&data)
            .and_then(|t| umbara_assets::write_atomic(&out, t).map_err(|e| e.to_string()))
        {
            Ok(()) => {
                self.refresh_assets();
                self.browser.ping(&out);
                self.console
                    .info(format!("Created a variant of {}", base.name()));
            }
            Err(e) => self.console.error(format!("{}: {e}", out.display())),
        }
    }

    /// Whether placing the prefab `guid` in the open scene would put a prefab inside itself
    /// (the open scene being a prefab that it holds, or that one).
    fn would_nest_in_itself(&mut self, guid: &str) -> bool {
        let Some(open) = self
            .scene_path
            .as_deref()
            .filter(|p| AssetKind::of(p) == AssetKind::Prefab)
            .and_then(|p| self.db.guid(p))
            .map(str::to_owned)
        else {
            return false;
        };
        if open == guid {
            return true;
        }
        let Some(p) = self.load_prefab(guid) else {
            return false;
        };
        let mut loaded: HashMap<String, SceneData> = HashMap::new();
        for g in self
            .db
            .of_kind(AssetKind::Prefab)
            .map(|a| a.guid.clone())
            .collect::<Vec<_>>()
        {
            if let Some(x) = self.load_prefab(&g) {
                loaded.insert(g, x.data.clone());
            }
        }
        prefab::depends_on(&p.data, &open, &|g| loaded.get(g).cloned())
    }

    // ---- Prefabs ----

    /// The prefab `guid`, read again if its file changed. A model is one too: what placing it
    /// makes, made again when its file or its import settings change.
    fn load_prefab(&mut self, guid: &str) -> Option<Rc<Prefab>> {
        let path = self.db.path(guid)?.to_owned();
        let is_model = AssetKind::of(&path) == AssetKind::Model;
        let modified = if is_model {
            crate::preview::model_modified(&path)
        } else {
            std::fs::metadata(&path).and_then(|m| m.modified()).ok()
        };
        if let Some((m, p)) = self.prefabs.get(guid)
            && *m == modified
        {
            return Some(p.clone());
        }
        if is_model {
            let model = match self.cache.model(&self.db, guid) {
                Ok(m) => m,
                Err(e) => {
                    self.console.error(format!("{}: {e}", path.display()));
                    return None;
                }
            };
            let p = Rc::new(crate::preview::model_prefab(
                guid,
                &Self::scene_name(&path),
                &model,
            ));
            self.prefabs.insert(guid.to_owned(), (modified, p.clone()));
            return Some(p);
        }
        let text = std::fs::read_to_string(&path).ok()?;
        match Prefab::from_ron(guid, &text) {
            Ok(p) => {
                let p = Rc::new(p);
                self.prefabs.insert(guid.to_owned(), (modified, p.clone()));
                Some(p)
            }
            Err(e) => {
                self.console.error(format!("{}: {e}", path.display()));
                None
            }
        }
    }

    /// Brings every instance of these prefabs up to date; `undoable` makes it an action.
    fn sync_instances(&mut self, guids: &[String], undoable: bool) {
        for guid in guids {
            let roots = prefab::instances(&self.scene, guid);
            if roots.is_empty() {
                continue;
            }
            let Some(p) = self.load_prefab(guid) else {
                continue;
            };
            for root in roots {
                if undoable {
                    self.history.touch_tree(&self.scene, root);
                }
                prefab::sync(&mut self.scene, root, &p);
                if undoable {
                    // What the prefab added.
                    for e in self.scene.subtree(root) {
                        self.history.touch(&self.scene, e);
                    }
                }
            }
            if undoable {
                self.history.label(format!("Update {}", p.name()));
            }
        }
    }

    /// Entities dropped on a Project folder: each becomes a prefab there, and an instance of
    /// it where it is.
    fn create_prefabs(&mut self, dir: &Path, ids: &[EntityId]) {
        if self.playing.is_some() {
            self.console.warn("Prefabs are made outside Play mode");
            return;
        }
        for &id in ids {
            let Some(root) = self.scene.entity(id) else {
                continue;
            };
            let name = self.scene.name(root);
            let (data, map) = prefab::make(&self.scene, root);
            let path = project_browser::unique(dir, &name, "uprefab");
            let written = umbara_scene::data_to_ron(&data)
                .and_then(|t| umbara_assets::write_atomic(&path, t).map_err(|e| e.to_string()));
            if let Err(e) = written {
                self.console.error(format!("{}: {e}", path.display()));
                continue;
            }
            self.refresh_assets();
            let Some(guid) = self.db.guid(&path).map(str::to_owned) else {
                continue;
            };
            self.history.touch_tree(&self.scene, root);
            prefab::link(&mut self.scene, &guid, root, &map);
            self.history.label(format!("Create Prefab {name}"));
            self.console.info(format!("Created prefab {name}"));
        }
    }

    fn instantiate_prefab(&mut self, path: &Path, at: Vec3, parent: Option<Entity>) {
        let Some(guid) = self.db.guid(path).map(str::to_owned) else {
            return;
        };
        if self.would_nest_in_itself(&guid) {
            self.console
                .error("A prefab can't be placed inside itself, nor inside one it holds");
            return;
        }
        let Some(p) = self.load_prefab(&guid) else {
            return;
        };
        let Some(root) = prefab::instantiate(&mut self.scene, &p, parent, None) else {
            return;
        };
        let mut t = self.scene.transform(root);
        t.position = match parent {
            Some(q) => self.scene.global_matrix(q).inverse().transform_point3(at),
            None => at,
        };
        self.scene.set_transform(root, t);
        self.history.created(&self.scene, root);
        self.history.label(format!("Add {}", p.name()));
        self.selection.set(Some(root));
    }

    /// Edit a prefab on its own: it opens as the scene, and Back returns to the scene.
    fn open_prefab_mode(&mut self, path: &Path) {
        let back = match &self.prefab_return {
            Some(b) => Some(b.clone()),
            None => self.scene_path.clone(),
        };
        self.load_scene(path);
        if self.scene_path.as_deref() == Some(path) {
            self.prefab_return = back;
        }
    }

    fn prefab_path(&self, guid: &str) -> Option<PathBuf> {
        self.db.path(guid).map(Path::to_owned)
    }

    /// Whether a prefab link is to a model: its instances follow the file, which they can't
    /// change (nothing is applied to it, and it doesn't open as a prefab).
    fn links_to_model(&mut self, guid: &str) -> bool {
        let model = self
            .db
            .get(guid)
            .is_some_and(|a| a.kind == AssetKind::Model);
        if model {
            self.console.warn(
                "A model's instances can't change the model: edit its file, or Unpack the instance",
            );
        }
        model
    }

    /// Shows an asset in the Project panel (a model's mesh or material: the model).
    fn ping(&mut self, guid: &str) {
        let guid = guid.split('#').next().unwrap_or(guid);
        if let Some(path) = self.prefab_path(guid) {
            self.browser.ping(&path);
            self.bottom = Bottom::Project;
            self.show_area(Area::Bottom);
        }
    }

    /// Whether `why` (a bake, Apply to Prefab: what writes files from the scene) has to wait
    /// for the game to stop, as the console then says. What Play changes doesn't stay.
    fn refuse_in_play(&mut self, why: &str) -> bool {
        if self.playing.is_none() {
            return false;
        }
        self.console.error(why);
        self.bottom = Bottom::Console;
        true
    }

    fn apply_prefab(&mut self, root: Entity) {
        if self.refuse_in_play(PLAYING_APPLY) {
            return;
        }
        let Some(guid) = self
            .scene
            .get::<umbara_scene::components::PrefabLink>(root)
            .map(|l| l.prefab.0)
        else {
            return;
        };
        if self.links_to_model(&guid) {
            return;
        }
        let (Some(p), Some(path)) = (self.load_prefab(&guid), self.prefab_path(&guid)) else {
            return;
        };
        self.history.touch_tree(&self.scene, root);
        let data = prefab::apply(&mut self.scene, root, &p);
        self.save_applied_prefab(guid, path, data);
    }

    /// One override of `e` into its prefab, which every instance then follows.
    fn apply_override(&mut self, e: Entity, field: &str) {
        if self.refuse_in_play(PLAYING_APPLY) {
            return;
        }
        let Some(guid) = self
            .scene
            .get::<umbara_scene::components::PrefabLink>(e)
            .map(|l| l.prefab.0)
        else {
            return;
        };
        if self.links_to_model(&guid) {
            return;
        }
        let (Some(p), Some(path), Some(root)) = (
            self.load_prefab(&guid),
            self.prefab_path(&guid),
            prefab::instance_root(&self.scene, e),
        ) else {
            return;
        };
        self.history.touch_tree(&self.scene, root);
        match prefab::apply_path(&mut self.scene, e, &p, field) {
            Some(data) => self.save_applied_prefab(guid, path, data),
            None => self
                .console
                .error(format!("{field} can't be applied to the prefab")),
        }
    }

    /// The prefab `guid`'s new data, written to `path`: its instances (and the prefabs that
    /// hold it, with theirs) follow, in the same action.
    fn save_applied_prefab(&mut self, guid: String, path: PathBuf, data: umbara_scene::SceneData) {
        // What the nested prefabs override, now that their entities changed.
        let mut inner: HashMap<String, Rc<Prefab>> = HashMap::new();
        for g in prefab::nested(&data) {
            if let Some(x) = self.load_prefab(&g) {
                inner.insert(g, x);
            }
        }
        let data = prefab::refresh_nested(&data, &|g| {
            inner
                .get(g)
                .map(|x| Prefab::new(g.to_owned(), x.data.clone()))
        });
        // The file as it was, for undo (which writes it back).
        self.history
            .touch_file(&path, std::fs::read_to_string(&path).ok());
        match umbara_scene::data_to_ron(&data)
            .and_then(|t| umbara_assets::write_atomic(&path, t).map_err(|e| e.to_string()))
        {
            Ok(()) => {
                // Every other instance follows now, in the same action.
                let fresh = Rc::new(Prefab::new(guid.clone(), data));
                let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                self.prefabs.insert(guid.clone(), (modified, fresh.clone()));
                for r in prefab::instances(&self.scene, &guid) {
                    self.history.touch_tree(&self.scene, r);
                    prefab::sync(&mut self.scene, r, &fresh);
                }
                // And the prefabs that hold it, with their instances.
                for g in self.update_dependents(std::slice::from_ref(&guid)) {
                    let Some(dep) = self.load_prefab(&g) else {
                        continue;
                    };
                    for r in prefab::instances(&self.scene, &g) {
                        self.history.touch_tree(&self.scene, r);
                        prefab::sync(&mut self.scene, r, &dep);
                    }
                }
                self.history
                    .label(format!("Apply to Prefab {}", fresh.name()));
                let _ = self.db.refresh();
            }
            Err(e) => self.console.error(format!("{}: {e}", path.display())),
        }
    }

    fn on_prefab(&mut self, root: Entity, what: &str) {
        let Some(guid) = self
            .scene
            .get::<umbara_scene::components::PrefabLink>(root)
            .map(|l| l.prefab.0)
        else {
            return;
        };
        let Some(p) = self.load_prefab(&guid) else {
            return;
        };
        self.history.touch_tree(&self.scene, root);
        match what {
            "revert" => {
                prefab::revert(&mut self.scene, root, &p);
                self.history
                    .label(format!("Revert {}", self.scene.name(root)));
            }
            _ => {
                prefab::unpack(&mut self.scene, root);
                self.history
                    .label(format!("Unpack {}", self.scene.name(root)));
            }
        }
    }

    fn inspector_action(&mut self, action: inspector::Action) {
        match action {
            inspector::Action::OpenPrefab(guid) => {
                if self.links_to_model(&guid) {
                    return;
                }
                if let Some(path) = self.prefab_path(&guid) {
                    self.guard(Pending::OpenPrefab(path));
                }
            }
            inspector::Action::Ping(guid) => self.ping(&guid),
            inspector::Action::Reveal(path) => {
                if let Err(e) = crate::project_browser::reveal(&path) {
                    self.console.error(e);
                }
            }
            inspector::Action::PingEntity(id) => {
                if let Some(e) = self.scene.entity(id) {
                    self.hierarchy.ping(&self.scene, e);
                    self.show_area(Area::Hierarchy);
                }
            }
            inspector::Action::Error(e) => self.console.error(e),
            inspector::Action::OpenScript(path) => self.open_script(&path, None),
            inspector::Action::OpenShaderGraph(path) => self.open_shader_graph(&path),
            inspector::Action::OpenAnimator(path) => self.open_animator(&path),
            inspector::Action::EditTagsAndLayers => {
                self.project_settings = true;
                self.settings_page = SettingsPage::TagsAndLayers;
            }
            inspector::Action::Apply(root) => self.apply_prefab(root),
            inspector::Action::Revert(root) => self.on_prefab(root, "revert"),
            inspector::Action::Unpack(root) => self.on_prefab(root, "unpack"),
            inspector::Action::ExtractMaterial(r) => self.extract_material(&r),
            inspector::Action::BakeReflectionProbes => self.bake_probes(),
            inspector::Action::CreateTerrainData(e) => self.create_terrain_data(e),
            inspector::Action::TerrainNeighbour(e, dx, dz) => self.terrain_neighbour(e, dx, dz),
            inspector::Action::ImportHeightmap(e) => self.import_heightmap(e),
            inspector::Action::ApplyOverride(e, path) => self.apply_override(e, &path),
            inspector::Action::RevertOverride(e, path) => {
                let guid = self
                    .scene
                    .get::<umbara_scene::components::PrefabLink>(e)
                    .map(|l| l.prefab.0);
                if let (Some(guid), Some(root)) = (guid, prefab::instance_root(&self.scene, e))
                    && let Some(p) = self.load_prefab(&guid)
                {
                    self.history.touch_tree(&self.scene, root);
                    prefab::revert_path(&mut self.scene, e, &p, &path);
                    self.history.label(format!("Revert {path}"));
                }
            }
        }
    }

    // ---- Scenes ----

    fn scene_name(path: &Path) -> String {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_owned())
    }

    /// Puts `scene` in place of the open one, keeping the selection and the hierarchy's open
    /// folds where the same entities are still there.
    fn replace_scene(&mut self, scene: Scene, selected: &[EntityId]) {
        let expanded: Vec<EntityId> = self
            .hierarchy
            .expanded
            .iter()
            .map(|&e| self.scene.id(e))
            .collect();
        // What the Inspector is locked on and the References window lists, by id: the new
        // scene's entities are made anew, and an old handle could name another of them.
        let locked = self.inspector_lock.as_ref().map(|l| {
            let mut l = l.clone();
            l.retain_alive(&self.scene);
            l.ids(&self.scene)
        });
        let referenced: Option<Vec<EntityId>> = self.references.as_ref().map(|r| {
            r.entities
                .iter()
                .filter(|&&e| self.scene.contains(e))
                .map(|&e| self.scene.id(e))
                .collect()
        });
        self.scene = scene;
        self.hierarchy.expanded = expanded
            .into_iter()
            .filter_map(|id| self.scene.entity(id))
            .collect();
        self.hierarchy.renaming = None;
        self.selection = Selection::from_ids(&self.scene, selected);
        self.inspector_lock = locked.map(|ids| Selection::from_ids(&self.scene, &ids));
        if let (Some(r), Some(ids)) = (&mut self.references, referenced) {
            r.entities = ids.iter().filter_map(|&id| self.scene.entity(id)).collect();
        }
    }

    /// Another scene is opened (or a new one): what pointed at the last one's entities goes.
    fn forget_scene_state(&mut self) {
        self.inspector_lock = None;
        self.references = None;
        // What the last bakes said was of the scene they were made in; those running for it
        // stop.
        self.cancel_bakes("another scene was opened");
        self.navigation.last = None;
        self.navigation.mesh = None;
        self.navigation.failed = None;
        self.occlusion.last = None;
        self.bakes.clear();
    }

    /// What a tab says of the scene's bake of `kind` in `guid` (none: not baked): when it was
    /// made and how big it is, and whether the scene has changed since (when it was baked in
    /// this session).
    fn bake_line(
        &mut self,
        kind: crate::bake_state::BakeKind,
        guid: &str,
    ) -> crate::bake_state::BakeLine {
        if guid.is_empty() {
            return Default::default();
        }
        let text = self.db.path(guid).and_then(crate::bake_state::describe);
        let version = self.history.version();
        let outdated = self
            .bakes
            .outdated(kind, guid, &self.scene, version)
            .unwrap_or(false);
        crate::bake_state::BakeLine { text, outdated }
    }

    /// What belongs to the open project, forgotten when another one opens (or it closes):
    /// what the Inspector shows or is locked on, the files the editors have open, the
    /// Animation window's preview, prefab mode.
    fn forget_project_state(&mut self) {
        self.end_animation_preview();
        self.timeline = crate::timeline::Timeline::default();
        self.forget_scene_state();
        self.inspected_asset = None;
        self.input_editor = crate::input_editor::InputEditor::default();
        self.graph_editor = crate::shader_graph::GraphEditor::default();
        self.script_graph = crate::script_graph::ScriptGraphEditor::default();
        self.animator_graph.clear();
        self.animator_followed = None;
        self.prefab_return = None;
        self.prefabs.clear();
        self.preview.stop();
        self.preview = crate::preview::Preview::default();
        self.thumb_images.clear();
        self.thumb_reads.clear();
        self.thumb_never.clear();
        self.thumb_versions.clear();
        self.browser.thumbs.clear();
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.forget_thumbnails();
        }
    }

    /// A scene was opened: nothing to undo, nothing unsaved.
    fn reset_history(&mut self) {
        self.history.clear();
        self.saved_version = self.history.version();
    }

    /// Opens the scene (or prefab) file at `path`, at once.
    fn load_scene(&mut self, path: &Path) {
        if let Some(used) = self.read_scene(path) {
            self.finish_scene(path, &used);
        }
    }

    /// Reads the scene file at `path` and shows it, its prefab instances as the file has
    /// them: the prefabs it has instances of (`None`: it couldn't be read).
    fn read_scene(&mut self, path: &Path) -> Option<Vec<String>> {
        self.stop();
        self.remember_scene_view();
        // The Animation window's preview (and recording) ends with the scene it posed.
        self.end_animation_preview();
        let loaded = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| Scene::from_ron(Self::scene_name(path), &text));
        match loaded {
            Ok(mut scene) => {
                // Shaders' global values outlive the scene.
                scene.shader_globals = std::mem::take(&mut self.scene.shader_globals);
                self.replace_scene(scene, &[]);
                self.forget_scene_state();
                self.vis = Visibility::default();
                self.hierarchy = Hierarchy::default();
                self.scene_path = Some(path.to_owned());
                Some(prefab::used(&self.scene))
            }
            Err(e) => {
                self.console.error(format!("{}: {e}", path.display()));
                self.bottom = Bottom::Console;
                None
            }
        }
    }

    /// The scene read from `path`, finished: its instances (of `used`) as their prefabs are
    /// now, its history starting here.
    fn finish_scene(&mut self, path: &Path, used: &[String]) {
        self.sync_instances(used, false);
        self.reset_history();
        self.restore_scene_view(path);
        let is_prefab = AssetKind::of(path) == AssetKind::Prefab;
        if !is_prefab {
            self.prefab_return = None;
            if let Some(p) = &self.project {
                p.set_last_scene(path);
            }
        }
        self.console.info(format!(
            "Opened {} {}",
            if is_prefab { "prefab" } else { "scene" },
            Self::scene_name(path)
        ));
    }

    fn new_scene(&mut self) {
        self.stop();
        self.end_animation_preview();
        self.remember_scene_view();
        // A new scene is seen from where any scene first is.
        self.scene_view.camera = crate::viewport::EditorCamera {
            two_d: self.scene_view.camera.two_d,
            ..Default::default()
        };
        let scene = Scene::default_3d("Untitled");
        self.replace_scene(scene, &[]);
        self.forget_scene_state();
        self.vis = Visibility::default();
        self.hierarchy = Hierarchy::default();
        self.scene_path = None;
        // Not a prefab being edited: nothing to go back to.
        self.prefab_return = None;
        self.reset_history();
    }

    /// Whether the open scene has changes not saved yet.
    pub fn is_dirty(&self) -> bool {
        self.dirty()
    }

    fn dirty(&self) -> bool {
        self.history.version() != self.saved_version
    }

    /// Saves the scene to its file (asking where, the first time). False if it wasn't saved.
    /// Notes in each prefab instance's entity of `list` what it changes from its prefab.
    fn update_overrides(&mut self, list: &[Entity]) {
        for &e in list {
            if !self.scene.contains(e) {
                continue;
            }
            let guid = self
                .scene
                .get::<umbara_scene::components::PrefabLink>(e)
                .map(|l| l.prefab.0);
            if let Some(guid) = guid
                && let Some(p) = self.load_prefab(&guid)
            {
                prefab::update_overrides(&mut self.scene, e, &p);
            }
        }
    }

    /// Every prefab instance's overrides noted again, so what's saved is what comes back
    /// when it's opened (an instance's values that aren't overrides come from its prefab).
    fn update_all_overrides(&mut self) {
        let linked: Vec<Entity> = self
            .scene
            .world()
            .query::<(Entity, &umbara_scene::components::PrefabLink)>()
            .iter()
            .map(|(e, _)| e)
            .collect();
        self.update_overrides(&linked);
    }

    fn save_scene(&mut self) -> bool {
        let Some(path) = self.scene_path.clone() else {
            return self.save_scene_as();
        };
        // The Animation window's preview poses the scene for a while: the scene as it was
        // before it is what's saved.
        let previewed = self.timeline.preview.as_ref().map(|p| p.before.clone());
        if self.playing.is_none() && previewed.is_none() {
            self.update_all_overrides();
        }
        let data = match (&self.playing, previewed) {
            (Some(p), _) => p.before.clone(),
            (None, Some(before)) => before,
            (None, None) => self.scene.to_data(),
        };
        match umbara_scene::data_to_ron(&data).and_then(|text| {
            umbara_assets::write_atomic(&path, text).map_err(|e| format!("{}: {e}", path.display()))
        }) {
            Ok(()) => {
                // While playing, what's written is the scene from before Play, whose history
                // is the editor's (Play's is apart).
                self.saved_version = match &self.playing {
                    Some(p) => p.edit_history.version(),
                    None => self.history.version(),
                };
                if let Some(p) = &self.project {
                    p.set_last_scene(&path);
                }
                self.console
                    .info(format!("Saved scene {}", Self::scene_name(&path)));
                self.refresh_assets();
                true
            }
            Err(e) => {
                self.console.error(e);
                self.bottom = Bottom::Console;
                false
            }
        }
    }

    /// Asks where to save the Game view's screenshot (the project's `Screenshots` folder
    /// first) and saves it as PNG.
    fn save_screenshot(&mut self, img: Option<umbara_assets::ImageData>) {
        let Some(img) = img else {
            self.console
                .error("The screenshot couldn't be taken (no camera renders the scene?)");
            self.bottom = Bottom::Console;
            return;
        };
        let dir = match &self.project {
            Some(p) => p.screenshots(),
            None => std::env::temp_dir(),
        };
        let _ = std::fs::create_dir_all(&dir);
        let suggested = viewport::next_screenshot(&dir, &self.scene.name);
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Save screenshot")
            .set_directory(&dir)
            .set_file_name(
                suggested
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            )
            .add_filter("PNG image", &["png"])
            .save_file()
        else {
            return;
        };
        if path
            .extension()
            .is_none_or(|e| !e.eq_ignore_ascii_case("png"))
        {
            path.set_extension("png");
        }
        let saved = umbara_assets::pak::encode_png(&img)
            .and_then(|bytes| umbara_assets::write_atomic(&path, bytes).map_err(|e| e.to_string()));
        match saved {
            Ok(()) => self.console.info(format!(
                "Screenshot saved ({} × {}): {}",
                img.width,
                img.height,
                path.display()
            )),
            Err(e) => {
                self.console.error(format!("{}: {e}", path.display()));
                self.bottom = Bottom::Console;
            }
        }
    }

    fn save_scene_as(&mut self) -> bool {
        let Some(project) = &self.project else {
            return false;
        };
        let dir = project.assets().join("Scenes");
        let _ = std::fs::create_dir_all(&dir);
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Save scene")
            .set_directory(&dir)
            .set_file_name(format!("{}.uscene", self.scene.name))
            .add_filter("Umbara scene", &["uscene"])
            .save_file()
        else {
            return false;
        };
        if path.extension().is_none_or(|e| e != "uscene") {
            path.set_extension("uscene");
        }
        if !path.starts_with(project.assets()) {
            self.console
                .error("Scenes go inside the project's assets folder");
            self.bottom = Bottom::Console;
            return false;
        }
        self.scene.name = Self::scene_name(&path);
        self.scene_path = Some(path);
        self.save_scene()
    }

    fn pick_scene(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open scene")
            .set_directory(project.assets())
            .add_filter("Umbara scene", &["uscene"])
            .pick_file()
        {
            self.guard(Pending::OpenScene(path));
        }
    }

    /// Runs `p` now, or asks first about unsaved changes.
    fn guard(&mut self, p: Pending) {
        if self.project.is_some() && self.dirty() {
            self.pending = Some(p);
        } else {
            self.run(p);
        }
    }

    fn run(&mut self, p: Pending) {
        match p {
            Pending::OpenScene(path) => self.start_opening_scene(&path),
            Pending::OpenPrefab(path) => self.open_prefab_mode(&path),
            Pending::NewScene => self.new_scene(),
            Pending::CloseProject => self.close_project(),
            Pending::OpenProject(path) => self.start_opening_project(&path),
            Pending::Quit => {
                self.quitting = true;
                self.saved_version = self.history.version();
            }
        }
    }

    // ---- Undo ----

    fn selected_ids(&self) -> Vec<EntityId> {
        self.selection.ids(&self.scene)
    }

    /// Before the panels run: what they edit (the selection) is noted as it is.
    fn watch(&mut self) {
        let _s = umbara_assets::profile::scope("Editor: Watching Files");
        // The Animation window's preview isn't an edit: the scene goes back afterwards.
        // What the Inspector shows: the selection, and what it's locked on.
        if self.playing.is_none() && !self.timeline.previewing() {
            for e in self.inspected_entities() {
                self.history.touch(&self.scene, e);
            }
        }
    }

    /// What the Inspector shows: the selection, and what it's locked on.
    fn inspected_entities(&self) -> Vec<Entity> {
        let mut out = self.selection.as_slice().to_vec();
        if let Some(lock) = &self.inspector_lock {
            for &e in lock.as_slice() {
                if !out.contains(&e) {
                    out.push(e);
                }
            }
        }
        out
    }

    /// In Play, before the game's frame: the scripts' fields the Inspector shows that were
    /// edited there (or undone) since the game last had them go to the game, which reads them
    /// in its next update.
    fn push_script_fields(&mut self) {
        let entities = self.inspected_entities();
        let Some(p) = self.playing.as_mut() else {
            return;
        };
        let Some(rt) = p.runtime.as_mut() else {
            return;
        };
        for e in entities {
            let Some(scripts) = self.scene.get::<Scripts>(e) else {
                continue;
            };
            let id = self.scene.id(e);
            for (slot, s) in scripts.slots.iter().enumerate() {
                for f in &s.fields {
                    let key = (id, slot, f.name.clone());
                    if p.script_fields
                        .get(&key)
                        .is_some_and(|seen| *seen != f.value)
                    {
                        rt.set_instance_field(id, slot, &f.name, &f.value);
                        p.script_fields.insert(key, f.value.clone());
                    }
                }
            }
        }
    }

    /// In Play, after the game's frame: the scripts' fields the Inspector shows, as the game
    /// has them now (what the scripts changed shows).
    fn pull_script_fields(&mut self) {
        let entities = self.inspected_entities();
        let Some(p) = self.playing.as_mut() else {
            return;
        };
        let Some(rt) = p.runtime.as_ref() else {
            return;
        };
        for e in entities {
            let Some(mut scripts) = self.scene.get::<Scripts>(e) else {
                continue;
            };
            let id = self.scene.id(e);
            let mut changed = false;
            for (slot, s) in scripts.slots.iter_mut().enumerate() {
                for (name, v) in rt.instance_fields(id, slot) {
                    if s.field(&name) != Some(&v) {
                        s.set_field(&name, v.clone());
                        changed = true;
                    }
                    p.script_fields.insert((id, slot, name), v);
                }
            }
            if changed {
                self.scene.insert(e, scripts);
            }
        }
    }

    /// In Play, after the game's frame and before the panels: the selection is noted again as
    /// the game left it, so only what's edited in the panels becomes an action (not the
    /// game's moves). An edit under way (a drag, a field being typed in) keeps its start.
    fn watch_play(&mut self, ctx: &egui::Context) {
        if self.playing.is_none() {
            return;
        }
        let busy = ctx.input(|i| i.pointer.any_down()) || ctx.memory(|m| m.focused().is_some());
        if !busy && !self.history.pending() {
            self.history.renote();
        }
        for e in self.inspected_entities() {
            self.history.touch(&self.scene, e);
        }
    }

    /// Once nothing is mid-edit (a drag, a field being typed in), what changed becomes an
    /// action (in Play too, Play's own: see `watch_play`).
    fn record(&mut self, ctx: &egui::Context) {
        if self.timeline.previewing() {
            return;
        }
        // Terrains brushed: their files written once the pointer is let go.
        for e in crate::terrain_tools::flush(ctx, &self.db, &mut self.history) {
            self.console.error(e);
        }
        let busy = ctx.input(|i| i.pointer.any_down()) || ctx.memory(|m| m.focused().is_some());
        if !busy {
            let ids = self.selected_ids();
            // Edits come from input (a click, a key, a drop) or name themselves; otherwise
            // the noted states are only compared now and then, and nothing is snapshotted.
            self.idle_frames += 1;
            let input = ctx.input(|i| {
                i.events.iter().any(|e| {
                    !matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_))
                })
            });
            if !input && !self.history.pending() && self.idle_frames < 30 {
                self.history.note_selection(&ids);
                return;
            }
            self.idle_frames = 0;
            if !self.history.pending() && !self.history.changed(&self.scene) {
                self.history.note_selection(&ids);
                return;
            }
            // What the edit changed in prefab instances is an override: in every entity it
            // touched, not only the selection (a material dropped on another one, an edit
            // that ends after the selection moved on).
            let mut touched: Vec<Entity> = self
                .history
                .touched()
                .into_iter()
                .filter_map(|id| self.scene.entity(id))
                .collect();
            for e in self.inspected_entities() {
                if !touched.contains(&e) {
                    touched.push(e);
                }
            }
            self.update_overrides(&touched);
            self.history.commit(&self.scene, &ids);
        }
    }

    /// Undoes the last edit (in Play, the last edit made while playing).
    pub fn undo(&mut self) {
        let ids = self.selected_ids();
        self.history.commit(&self.scene, &ids);
        if let Some(selected) = self.history.undo(&mut self.scene) {
            self.after_history(&selected);
        }
        self.reload_written();
    }

    pub fn redo(&mut self) {
        let ids = self.selected_ids();
        self.history.commit(&self.scene, &ids);
        if let Some(selected) = self.history.redo(&mut self.scene) {
            self.after_history(&selected);
        }
        self.reload_written();
    }

    /// Makes the thumbnails the Project panel shows and lacks (or that went out of date): images
    /// from their pixels, materials, models and prefabs rendered. A few renders a frame; the
    /// panel is drawn again until they're all there.
    fn update_thumbnails(&mut self, ctx: &egui::Context) {
        const RENDERS_A_FRAME: usize = 3;
        let px = (64.0 * ctx.pixels_per_point()).round() as u32;
        let wanted = std::mem::take(&mut self.browser.wanted);
        let graphics = self.graphics_settings();
        let mut rendered = 0;
        let mut pending = false;
        for path in wanted {
            let Some(info) = self.db.get(self.db.guid(&path).unwrap_or_default()) else {
                continue;
            };
            let (guid, kind) = (info.guid.clone(), info.kind);
            let stamp = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                info.modified.hash(&mut h);
                h.finish()
            };
            if kind == AssetKind::Texture {
                if self
                    .thumb_images
                    .get(&path)
                    .is_some_and(|(s, _)| *s == stamp)
                {
                    continue;
                }
                if !self.cache.has_image(&guid) {
                    self.thumb_reads.insert(guid.clone());
                }
                match self.cache.image(&self.db, &guid) {
                    Some(img) => {
                        let small = umbara_assets::import::fit_size((*img).clone(), 128);
                        // Read for this alone (and held by nothing else): let go, not kept at
                        // its full size for the session for a 128-pixel picture.
                        if self.thumb_reads.remove(&guid) && std::sync::Arc::strong_count(&img) == 2
                        {
                            self.cache.forget_image(&guid);
                        }
                        let color = egui::ColorImage::from_rgba_unmultiplied(
                            [small.width as usize, small.height as usize],
                            &small.rgba,
                        );
                        let handle = ctx.load_texture(
                            format!("thumb:{}", path.display()),
                            color,
                            egui::TextureOptions::LINEAR,
                        );
                        self.browser
                            .thumbs
                            .insert(path.clone(), (handle.id(), false));
                        self.thumb_images.insert(path, (stamp, handle));
                    }
                    None => pending = true,
                }
                continue;
            }
            let Some(gpu) = self.gpu.as_mut() else {
                continue;
            };
            // One that can't be made (nothing to show, an import that failed): not tried
            // again until its file or what's imported changes.
            let generation = self.cache.generation();
            if self.thumb_never.get(&path) == Some(&(stamp, generation)) {
                continue;
            }
            let key = format!("thumb:{}", path.display());
            // What it shows: the file (and a material's textures and shader as they load),
            // worked out again only when the file or what's imported changed.
            let version = match self.thumb_versions.get(&path) {
                Some(&(s, g, v)) if s == stamp && g == generation => v,
                _ => {
                    let v = thumb_version(&mut self.cache, &self.db, &guid, kind, stamp);
                    let g = self.cache.generation();
                    self.thumb_versions.insert(path.clone(), (stamp, g, v));
                    v
                }
            };
            let disc = kind == AssetKind::Material;
            // A post-processing material draws no surface: its icon.
            let post = disc
                && self
                    .cache
                    .material(&self.db, &guid)
                    .and_then(|m| self.cache.shader(&self.db, &m.shader).ok())
                    .is_some_and(|d| d.stage == umbara_assets::shader::Stage::Post);
            if post {
                self.browser.thumbs.remove(&path);
                continue;
            }
            if let Some(tex) = gpu.thumbnail_ready(&key, version, [px, px]) {
                self.browser.thumbs.insert(path, (tex, disc));
                continue;
            }
            if rendered >= RENDERS_A_FRAME {
                pending = true;
                continue;
            }
            let mut assets = Assets {
                db: &self.db,
                cache: &mut self.cache,
                graphics: &graphics,
            };
            let made = if disc {
                crate::preview::Made::Done(crate::preview::material_scene(&guid))
            } else {
                crate::preview::asset_scene(&path, &mut assets)
            };
            let scene = match made {
                crate::preview::Made::Done(scene) => scene,
                crate::preview::Made::Waiting => {
                    pending = true;
                    continue;
                }
                crate::preview::Made::Never(_) => {
                    // Its kind's icon shows instead.
                    self.browser.thumbs.remove(&path);
                    self.thumb_never
                        .insert(path, (stamp, self.cache.generation()));
                    continue;
                }
            };
            rendered += 1;
            // Models and prefabs: cut out, no background; materials: their sphere as lit.
            if let Some(tex) = gpu.thumbnail(&key, version, &scene, &mut assets, [px, px], !disc) {
                self.browser.thumbs.insert(path, (tex, disc));
            }
        }
        if pending || rendered > 0 {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    /// Notes an asset's `.meta` before its import settings change (so it can be undone).
    fn touch_meta(&mut self, guid: &str) {
        if let Some(path) = self.db.path(guid) {
            let meta = umbara_assets::meta_path(path);
            let before = std::fs::read_to_string(&meta).ok();
            self.history.touch_file(&meta, before);
        }
    }

    /// Assets an undo or redo wrote back: read again at once.
    fn reload_written(&mut self) {
        let written = self.history.take_written();
        if written.is_empty() {
            return;
        }
        let guids: Vec<String> = written
            .iter()
            .filter_map(|p| self.db.guid(p).map(str::to_owned))
            .collect();
        self.cache.invalidate(&guids);
        // Terrains' data is read again from their files, prefabs too.
        for g in &guids {
            umbara_scene::terrain::forget(g);
            self.prefabs.remove(g);
        }
        // Editors with the file open read it again, or they'd write their copy back.
        if self
            .graph_editor
            .path()
            .is_some_and(|p| written.iter().any(|w| w == p))
            && let Err(e) = self.graph_editor.reload()
        {
            self.console.error(e);
        }
        if self
            .script_graph
            .path()
            .is_some_and(|p| written.iter().any(|w| w == p))
            && let Err(e) = self.script_graph.reload()
        {
            self.console.error(e);
        }
        if self
            .input_editor
            .path()
            .is_some_and(|p| written.iter().any(|w| w == p))
            && let Err(e) = self.input_editor.reload()
        {
            self.console.error(e);
        }
        self.refresh_assets();
    }

    fn after_history(&mut self, selected: &[EntityId]) {
        self.selection = Selection::from_ids(&self.scene, selected);
        self.hierarchy.renaming = None;
    }

    // ---- Play mode ----

    fn play(&mut self) {
        if self.playing.is_some() {
            return;
        }
        self.end_animation_preview();
        let before = self.scene.to_data();
        let actions = self.input_actions();
        let layers = self.tags_and_layers().layers;
        let graphics = self.graphics_settings();
        let physics = self.physics_settings();
        let debugger = self.script_debugger();
        let source = crate::project::ProjectSource(&self.db);
        let runtime = match debugger {
            Some(d) => Runtime::new_debugged(&self.scene, &source, &d),
            None => Runtime::new(&self.scene, &source),
        };
        let runtime = match runtime {
            Ok(mut rt) => {
                rt.set_input_actions(actions);
                rt.set_layers(&layers);
                rt.set_graphics(&graphics);
                rt.set_physics_settings(&physics);
                if let Some(project) = &self.project {
                    rt.set_saves(umbara_script::save::Saves::at(
                        project.root.join(crate::project::LIBRARY).join("Saves"),
                    ));
                }
                rt.set_app_info(self.app_info());
                Some(rt)
            }
            Err(e) => {
                self.console.error(format!("Scripts can't run: {e}"));
                None
            }
        };
        let audio = umbara_audio::Audio::new();
        if let Some(e) = audio.error() {
            self.console.warn(e.to_owned());
        }
        self.playing = Some(Playing {
            before,
            name: self.scene.name.clone(),
            runtime,
            graphics,
            paused: false,
            step: false,
            last_reload: Instant::now(),
            audio,
            ui: umbara_runtime::ui::UiState::default(),
            loads: Vec::new(),
            // What's edited while playing is undone while playing, and forgotten with it.
            edit_history: {
                let apart = self.history.apart();
                std::mem::replace(&mut self.history, apart)
            },
            script_fields: HashMap::new(),
            fg: PlayFrameGen::default(),
        });
        self.center = Center::Game;
        self.game_focus = true;
        if self.console.clear_on_play {
            self.console.clear();
        }
        if self.maximize_on_play && self.maximized.is_none() {
            self.maximized = Some(Area::Center);
            self.unmaximize_on_stop = true;
        }
        self.drain_script_logs();
    }

    /// The debugger Play's scripts run with, when the preferences want one: listening from
    /// the first time (on the port they say; again on another if it changed).
    fn script_debugger(&mut self) -> Option<umbara_script::Debugger> {
        if !self.prefs.debug_scripts {
            return None;
        }
        let port = self.prefs.debugger_port;
        if self.debugger.as_ref().is_none_or(|(_, p)| *p != port) {
            let d = umbara_script::Debugger::new();
            let listening = match umbara_script::debugger::serve(d.clone(), port) {
                Ok(_) => Some(d),
                Err(e) => {
                    self.console.warn(format!(
                        "The script debugger can't listen on port {port} ({e}): change it in                          Preferences > Script Debugging"
                    ));
                    None
                }
            };
            // Failed: not tried again until the port changes.
            self.debugger = Some((listening, port));
        }
        let d = self.debugger.as_ref()?.0.clone()?;
        d.set_root(self.project.as_ref().map(|p| p.scripts_root()));
        Some(d)
    }

    /// What the game is, for `App`: the project's name and version, played in the editor.
    fn app_info(&self) -> umbara_script::app::AppInfo {
        let (name, version) = self.project.as_ref().map_or_else(Default::default, |p| {
            let name = if p.build.name.is_empty() {
                p.name.clone()
            } else {
                p.build.name.clone()
            };
            let version = if p.build.version.is_empty() {
                "1.0.0".to_owned()
            } else {
                p.build.version.clone()
            };
            (name, version)
        });
        umbara_script::app::AppInfo {
            editor: true,
            name,
            version,
            language: umbara_runtime::locale::system_language(),
        }
    }

    /// The lines the game's scripts drew (`Debug`), while playing.
    fn debug_lines(&self) -> Vec<umbara_script::DebugLine> {
        self.playing
            .as_ref()
            .and_then(|p| p.runtime.as_ref())
            .map(Runtime::debug_lines)
            .unwrap_or_default()
    }

    /// Back to the scene as it was before Play (the game's scripts hear it stop first).
    fn stop(&mut self) {
        if let Some(g) = &mut self.gamepads {
            g.stop_rumble();
        }
        let Some(mut p) = self.playing.take() else {
            return;
        };
        if let Some(rt) = &mut p.runtime {
            rt.quit(&mut self.scene);
        }
        self.playing = Some(p);
        self.drain_script_logs();
        let Some(p) = self.playing.take() else {
            return;
        };
        let selected = self.selected_ids();
        let scene = Scene::from_data(p.name.clone(), &p.before);
        self.replace_scene(scene, &selected);
        // The editor's history again, as the scene is (Play's goes with Play's changes), its
        // next actions numbered after Play's.
        let play_history = std::mem::replace(&mut self.history, p.edit_history);
        self.history.rejoin(&play_history);
        // What scripts did to the terrains doesn't stay: they're read from their files again.
        umbara_scene::terrain::forget_all();
        self.center = Center::Scene;
        if std::mem::take(&mut self.unmaximize_on_stop) {
            self.maximized = None;
        }
    }

    /// Keeps the editor within its frame rate limit (the window presents without VSync):
    /// always, except while playing with the game's VSync off.
    fn pace_frames(&mut self) {
        // With frame generation, the frames shown are kept apart (as VSync paces them in a
        // build).
        let fg_period = self
            .playing
            .as_ref()
            .filter(|p| !p.paused && p.graphics.frame_generation.is_on())
            .map(|p| p.fg.period.unwrap_or_default());
        let uncapped = self
            .playing
            .as_ref()
            .is_some_and(|p| !p.graphics.vsync && !p.paused)
            && fg_period.is_none();
        // The game's own frame rate (App.target_fps), when it asks for one under the limit.
        let game_fps = self
            .playing
            .as_ref()
            .and_then(|p| p.runtime.as_ref())
            .and_then(Runtime::target_fps);
        let limit = match game_fps {
            Some(fps)
                if self.prefs.frame_rate_limit == 0
                    || fps < f64::from(self.prefs.frame_rate_limit) =>
            {
                fps.round().max(1.0) as u32
            }
            _ => self.prefs.frame_rate_limit,
        };
        let uncapped = uncapped && game_fps.is_none();
        let now = Instant::now();
        if !uncapped && (limit > 0 || fg_period.is_some()) {
            let min = if limit > 0 {
                Duration::from_secs_f64(1.0 / f64::from(limit))
            } else {
                Duration::ZERO
            };
            let min = min.max(fg_period.unwrap_or_default());
            let since = now.duration_since(self.last_frame);
            if since < min {
                let _s = umbara_assets::profile::scope(crate::profiler::WAITING);
                std::thread::sleep(min - since);
            }
        }
        self.last_frame = Instant::now();
    }

    /// Ends the Animation window's preview: the scene as it was before it.
    fn end_animation_preview(&mut self) {
        if let Some(before) = self.timeline.end_preview() {
            let selected = self.selected_ids();
            let scene = Scene::from_data(self.scene.name.clone(), &before);
            self.replace_scene(scene, &selected);
        }
    }

    fn toggle_pause(&mut self) {
        if let Some(p) = &mut self.playing {
            p.paused = !p.paused;
        }
    }

    fn step(&mut self) {
        match &mut self.playing {
            Some(p) => {
                p.paused = true;
                p.step = true;
            }
            None => {
                self.play();
                if let Some(p) = &mut self.playing {
                    p.paused = true;
                }
            }
        }
    }

    fn drain_script_logs(&mut self) {
        let Some(rt) = self.playing.as_mut().and_then(|p| p.runtime.as_mut()) else {
            return;
        };
        for line in rt.take_logs() {
            let level = match line.level {
                umbara_script::Level::Info => Level::Info,
                umbara_script::Level::Warning => Level::Warning,
                umbara_script::Level::Error => Level::Error,
            };
            self.console.log(level, line.text);
            if level == Level::Error {
                self.bottom = Bottom::Console;
                if self.console.error_pause
                    && let Some(p) = &mut self.playing
                {
                    p.paused = true;
                }
            }
        }
    }

    /// A click on the Game view gives the game the keyboard and the mouse; one anywhere else
    /// takes them back for the editor.
    fn follow_game_focus(&mut self, ctx: &egui::Context) {
        if self.playing.is_none() || self.center != Center::Game {
            self.game_focus = false;
            return;
        }
        let press = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::PointerButton {
                    pos, pressed: true, ..
                } => Some(*pos),
                _ => None,
            })
        });
        if let Some(pos) = press {
            self.game_focus = self.game_rect.is_some_and(|r| r.contains(pos));
        }
        // Escape lets a locked pointer go (a click on the game takes it again).
        if self.game_cursor.locked && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.game_focus = false;
        }
    }

    /// The pointer as the game's scripts want it, while the game has the focus and runs:
    /// locked in the Game view (and hidden) or not, shown or not.
    fn apply_game_cursor(&mut self, ctx: &egui::Context) {
        let want = match &self.playing {
            Some(p) if self.game_focus && !p.paused => {
                p.runtime.as_ref().map(Runtime::cursor).unwrap_or_default()
            }
            _ => umbara_script::Cursor::default(),
        };
        if want != self.game_cursor {
            // Locked where the platform can; on Windows, kept in the window and put back
            // in the middle each frame.
            let grab = if !want.locked {
                egui::viewport::CursorGrab::None
            } else if cfg!(windows) {
                egui::viewport::CursorGrab::Confined
            } else {
                egui::viewport::CursorGrab::Locked
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorGrab(grab));
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(want.shown()));
            self.game_cursor = want;
        }
        if want.locked
            && let Some(r) = self.game_rect
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorPosition(r.center()));
        }
    }

    /// Whether the game gets the keyboard and the mouse.
    pub fn game_has_focus(&self) -> bool {
        self.game_focus
    }

    /// One frame of the game: input, scripts, hot reload.
    fn run_game(&mut self, ctx: &egui::Context) {
        let Some(p) = &mut self.playing else {
            return;
        };
        // Paused, the game waits: frames come with input (or a step) only.
        if !p.paused || p.step {
            ctx.request_repaint();
        }
        p.audio.set_paused(p.paused && !p.step);
        // Paused, the gamepads are still (scripts shake them again as it goes on).
        if p.paused
            && !p.step
            && let Some(g) = &mut self.gamepads
        {
            g.stop_rumble();
        }
        if p.paused && !p.step {
            // Paused, the Game view is drawn as the scene is (edits show).
            p.fg.next.clear();
            p.fg.now = None;
            return;
        }
        // Frame generation: a frame made before shown, the game not moving on (its input
        // kept for the next frame it sees).
        let shown_before = if p.step { None } else { p.fg.next.pop_front() };
        let dt = if p.step {
            1.0 / 60.0
        } else if shown_before.is_some() {
            0.0
        } else {
            (ctx.input(|i| i.stable_dt) + std::mem::take(&mut p.fg.skipped)).min(0.1)
        };
        if let Some(f) = shown_before {
            p.fg.now = Some(f);
            p.fg.skipped += ctx.input(|i| i.stable_dt);
        } else {
            p.step = false;
            p.fg.next.clear();
            // As many frames shown for this one as the settings say, or Auto chooses: up to
            // the editor's frame rate limit, from the GPU's time (the editor's own work can't
            // go on while frames are shown).
            let display_hz = match self.prefs.frame_rate_limit {
                0 => 60.0,
                n => n as f32,
            };
            let multiplier =
                p.fg.choice
                    .multiplier(p.graphics.frame_generation, display_hz, p.fg.gpu_ms, dt);
            p.fg.now = Some(viewport::GameFrame::Draw { multiplier });
        }
        // Keys and the mouse go to the game only while it has the focus, and not while a
        // field is being typed in.
        let focused = self.game_focus && !ctx.egui_wants_keyboard_input();
        let mut input = ctx.input(|i| {
            let mut input = umbara_script::Input::default();
            if focused {
                input.down = i.keys_down.iter().map(|&k| key_name(k)).collect();
                // The modifiers by name, as the player reports them.
                for (name, on) in [
                    ("shift", i.modifiers.shift),
                    ("ctrl", i.modifiers.ctrl),
                    ("alt", i.modifiers.alt),
                ] {
                    if on {
                        input.down.insert(name.to_owned());
                    }
                }
                for e in &i.events {
                    match e {
                        egui::Event::Key {
                            key,
                            pressed,
                            repeat: false,
                            ..
                        } => {
                            let set = if *pressed {
                                &mut input.pressed
                            } else {
                                &mut input.released
                            };
                            set.insert(key_name(*key));
                        }
                        egui::Event::Text(t) => input.text.push_str(t),
                        egui::Event::PointerButton {
                            button, pressed, ..
                        } => {
                            let n = match button {
                                egui::PointerButton::Primary => 0,
                                egui::PointerButton::Secondary => 1,
                                egui::PointerButton::Middle => 2,
                                _ => continue,
                            };
                            let set = if *pressed {
                                &mut input.pressed
                            } else {
                                &mut input.released
                            };
                            set.insert(format!("mouse{n}"));
                        }
                        _ => {}
                    }
                }
            }
            // The pointer from the Game view's top left, as the player counts it from the
            // window's; the view's size is the screen's.
            let view = self.game_rect.unwrap_or(egui::Rect::ZERO);
            if self.game_cursor.locked {
                input.mouse = [view.width() / 2.0, view.height() / 2.0];
            } else if let Some(pos) = i.pointer.latest_pos() {
                input.mouse = [pos.x - view.min.x, pos.y - view.min.y];
            }
            input.screen = [view.width(), view.height()];
            if !focused {
                return input;
            }
            // Locked, the mouse's own motion (the pointer is put back each frame).
            let d = if self.game_cursor.locked {
                i.pointer.motion().unwrap_or_default()
            } else {
                i.pointer.delta()
            };
            input.mouse_delta = [d.x, -d.y];
            input.wheel = i.smooth_scroll_delta.y / 50.0;
            input.buttons = [
                i.pointer.button_down(egui::PointerButton::Primary),
                i.pointer.button_down(egui::PointerButton::Secondary),
                i.pointer.button_down(egui::PointerButton::Middle),
            ];
            input
        });
        self.gamepads
            .get_or_insert_with(umbara_runtime::Gamepads::new)
            .poll(&mut input);
        if shown_before.is_some() {
            let skipped = std::mem::take(&mut p.fg.input);
            p.fg.input = input.after(skipped);
            return;
        }
        let input = input.after(std::mem::take(&mut p.fg.input));
        if let Some(rt) = &mut p.runtime {
            if p.last_reload.elapsed() > Duration::from_millis(500) {
                p.last_reload = Instant::now();
                for path in rt.hot_reload() {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                    self.console
                        .info(format!("Reloaded {}", name.unwrap_or_default()));
                }
            }
            // The meshes colliders wait for.
            for r in rt.wanted_meshes() {
                if let Some(m) = self.cache.mesh(&self.db, &r) {
                    rt.provide_mesh(&r, m);
                }
            }
            for r in rt.wanted_animators() {
                match umbara_runtime::frame::animator(&self.db, &mut self.cache, &r) {
                    Some(c) => rt.provide_animator(&r, c),
                    None => rt.missing_animation(&r, "animator controller"),
                }
            }
            for r in rt.wanted_animation_clips() {
                match umbara_runtime::frame::animation_clip(&self.db, &mut self.cache, &r) {
                    Some(c) => rt.provide_animation_clip(&r, c),
                    None => rt.missing_animation(&r, "animation clip"),
                }
            }
            for r in rt.wanted_physics_materials() {
                if let Some(m) =
                    umbara_runtime::frame::physics_material(&self.db, &mut self.cache, &r)
                {
                    rt.provide_physics_material(&r, m);
                }
            }
            if let Some(g) = rt.wanted_navmesh(&self.scene) {
                rt.provide_navmesh(&g, umbara_assets::AssetSource::load_navmesh(&self.db, &g));
            }
            // The Game view is the game's window.
            rt.set_window(umbara_script::app::WindowInfo {
                fullscreen: self.maximized.is_some(),
                size: self.game_px,
                scale: ctx.pixels_per_point(),
                ..Default::default()
            });
            // The interface: the pointer over the Game view, in the game's pixels.
            let mut input = input;
            if let Some(rect) = self.game_rect {
                let px = [self.game_px[0] as f32, self.game_px[1] as f32];
                let to_px = px[0] / rect.width().max(1.0);
                let pointer = ctx
                    .input(|i| i.pointer.latest_pos())
                    .filter(|p| rect.contains(*p))
                    .map(|p| ((p - rect.min) * to_px).to_pos2());
                let mut ui_in = umbara_runtime::ui::ui_input(&input, pointer);
                // The Game view's own pointer button (the game's may be off without focus).
                ui_in.down = pointer.is_some() && ctx.input(|i| i.pointer.primary_down());
                let events = umbara_runtime::ui::interact(&mut self.scene, px, &ui_in, &mut p.ui);
                umbara_runtime::ui::send_events(&self.scene, rt, events);
                umbara_runtime::ui::tell_scripts(&self.scene, rt, &p.ui);
                input = umbara_runtime::ui::game_input(&input, &p.ui);
            }
            // The terrains' data (their colliders and scripts read it), loaded at once.
            umbara_runtime::terrain::ensure(&self.scene, &self.db);
            rt.update(&mut self.scene, dt, &input);
            // The gamepads shaking as scripts asked.
            if let Some(g) = &mut self.gamepads {
                g.rumble(&rt.take_rumbles(), dt);
            }
            umbara_runtime::ui::hear_scripts(&self.scene, rt, &mut p.ui);
            if let Some(g) = rt.take_graphics() {
                p.graphics = g;
            }
            // Sound: what scripts asked for, and sources following their entities.
            let commands = rt.take_audio_commands();
            let (db, cache) = (&self.db, &mut self.cache);
            p.audio
                .update(&self.scene, commands, &mut |g| cache.audio(db, g));
            // Sounds behind walls, muffled: the occlusion rays through the game's physics.
            p.audio
                .occlude(&self.scene, dt, &mut |from, to, mask, skip| {
                    rt.blocked(from, to, mask, skip)
                });
            p.audio.set_volume(rt.audio_volume() * self.game_volume);
            p.audio.set_time_scale(rt.time_scale());
            rt.set_audio_playing(p.audio.playing_in(&self.scene));
            rt.set_audio_times(p.audio.times_in(&self.scene));
            for w in p.audio.take_warnings() {
                self.console.warn(w);
            }
        }
        let requests = p
            .runtime
            .as_mut()
            .map(Runtime::take_scene_requests)
            .unwrap_or_default();
        let quit = p.runtime.as_ref().is_some_and(Runtime::quit_requested);
        // The editor's window isn't the game's: what it asks of it is left alone.
        if let Some(rt) = &mut p.runtime {
            rt.take_window_request();
        }
        self.drain_script_logs();
        if quit {
            self.stop();
        } else {
            self.scene_requests_while_playing(requests);
            self.step_scene_loads();
        }
    }

    /// A scene's text by its name (as `Scene.load` names it), from its file.
    fn scene_text(&self, name: &str) -> Result<String, String> {
        let path = self
            .db
            .of_kind(AssetKind::Scene)
            .find(|a| a.name() == name)
            .map(|a| a.path.clone())
            .ok_or_else(|| format!("there is no scene \"{name}\""))?;
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// What scripts asked for in Play mode: scenes replacing this one or joining it, now or
    /// over the next frames. Stop goes back to the scene that was open.
    fn scene_requests_while_playing(&mut self, requests: Vec<umbara_script::SceneRequest>) {
        for r in requests {
            let text = self.scene_text(&r.name);
            match (r.op, text) {
                (None, Ok(text)) => match Scene::from_ron(r.name.clone(), &text) {
                    Ok(next) => self.enter_scene_while_playing(next, &r.name, r.additive),
                    Err(e) => self.console.error(format!("{}: {e}", r.name)),
                },
                (None, Err(e)) => self.console.error(format!("Scene.load: {e}")),
                (Some(op), text) => {
                    let load = match text {
                        Ok(t) => {
                            umbara_runtime::loading::SceneLoad::start(op, &r.name, r.additive, t)
                        }
                        Err(e) => {
                            umbara_runtime::loading::SceneLoad::failed(op, &r.name, r.additive, e)
                        }
                    };
                    if let Some(p) = &mut self.playing {
                        p.loads.push(load);
                    }
                }
            }
        }
    }

    /// Asynchronous loads go on; one done takes over when its scripts allow.
    fn step_scene_loads(&mut self) {
        let Some(p) = &mut self.playing else {
            return;
        };
        let mut done = Vec::new();
        let mut i = 0;
        while i < p.loads.len() {
            let load = &mut p.loads[i];
            let progress = load.step(&self.db, &mut self.cache, Duration::from_millis(4));
            let op = load.op;
            let allowed = p
                .runtime
                .as_ref()
                .is_none_or(|rt| rt.activation_allowed(op));
            if let Some(rt) = &mut p.runtime {
                rt.set_load_progress(op, if load.finished() { 0.9 } else { progress * 0.9 });
            }
            if load.finished() && allowed {
                done.push(p.loads.remove(i));
            } else {
                i += 1;
            }
        }
        for mut load in done {
            let result = load.take();
            match &result {
                Ok(_) => {}
                Err(e) => self.console.error(format!("Scene.load_async: {e}")),
            }
            let error = result.as_ref().err().cloned();
            if let Ok(next) = result {
                self.enter_scene_while_playing(next, &load.name, load.additive);
            }
            if let Some(rt) = self.playing.as_mut().and_then(|p| p.runtime.as_mut()) {
                rt.finish_load(load.op, error);
            }
        }
    }

    /// `next` takes over while playing (what lives on goes into it), or joins the scene.
    fn enter_scene_while_playing(&mut self, next: Scene, name: &str, additive: bool) {
        let selected = self.selected_ids();
        let mut scene = std::mem::replace(&mut self.scene, Scene::new(""));
        // Another scene: its sounds start as new ones, those of what lives on go on (see
        // `Game::enter`).
        if !additive && let Some(p) = self.playing.as_mut() {
            p.audio.reset(&scene);
        }
        match self.playing.as_mut().and_then(|p| p.runtime.as_mut()) {
            Some(rt) => {
                let source = crate::project::ProjectSource(&self.db);
                if additive {
                    rt.add_scene(&mut scene, &next, name, &source);
                } else {
                    rt.change_scene(&mut scene, next, &source);
                }
            }
            None if !additive => scene = next,
            None => {}
        }
        self.replace_scene(scene, &selected);
        self.drain_script_logs();
    }

    // ---- Editing ----

    fn set_theme(&mut self, ctx: &egui::Context, kind: ThemeKind) {
        self.theme = kind;
        theme::apply(ctx, Tokens::for_kind(kind));
    }

    /// Makes `what` under `parent`, or at the top where the Scene view looks, and selects it.
    /// New data for a terrain that has none (in `Assets/Terrains`, named after it).
    fn create_terrain_data(&mut self, e: Entity) {
        if self.project.is_none() || !self.scene.contains(e) {
            return;
        }
        self.history.touch(&self.scene, e);
        let root = self.db.root().to_owned();
        let data = crate::terrain_tools::default_data();
        match crate::terrain_tools::create_data(&root, &mut self.scene, e, data) {
            Ok(_) => self.refresh_assets(),
            Err(err) => self.console.error(format!("Terrain data: {err}")),
        }
    }

    /// A terrain beside `e`, its ground carrying on from `e`'s edge; selected.
    fn terrain_neighbour(&mut self, e: Entity, dx: i32, dz: i32) {
        if self.project.is_none() || !self.scene.contains(e) {
            return;
        }
        let root = self.db.root().to_owned();
        match crate::terrain_tools::neighbour(&root, &mut self.scene, e, dx, dz) {
            Ok(n) => {
                self.history.created(&self.scene, n);
                self.history
                    .label(format!("Add Terrain {}", self.scene.name(n)));
                self.selection.set(Some(n));
                self.refresh_assets();
            }
            Err(err) => self.console.error(format!("Terrain neighbour: {err}")),
        }
    }

    /// A terrain's heights from a heightmap picked in a dialog (undoable).
    fn import_heightmap(&mut self, e: Entity) {
        let Some(_) = self
            .scene
            .get::<umbara_scene::components::Terrain>(e)
            .map(|t| t.data.0)
            .filter(|g| !g.is_empty())
        else {
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import Heightmap")
            .add_filter(
                "Heightmaps",
                &["png", "exr", "tif", "tiff", "jpg", "jpeg", "raw", "r16"],
            )
            .pick_file()
        else {
            return;
        };
        // It and its neighbours (their edges meet it) keep their files, for undo.
        let set = umbara_scene::terrain::TerrainSet::of(&self.scene);
        for t in &set.tiles {
            if let Some(p) = self.db.path(&t.guid) {
                self.history.touch_file_bytes(p, std::fs::read(p).ok());
            }
        }
        match crate::terrain_tools::import_heightmap(&self.scene, e, &path) {
            Ok(_) => {
                for t in &set.tiles {
                    if let (Some(p), Some(d)) = (
                        self.db.path(&t.guid),
                        umbara_scene::terrain::snapshot(&t.guid),
                    ) && let Err(err) = umbara_assets::write_atomic(p, d.to_bytes())
                    {
                        self.console.error(format!("{}: {err}", p.display()));
                    }
                }
                self.history.label("Import Heightmap");
            }
            Err(err) => self.console.error(format!("Heightmap: {err}")),
        }
    }

    fn create(&mut self, what: hierarchy::Create, parent: Option<Entity>) {
        // UI elements go under a canvas: the one above `parent`, or a new one.
        let in_canvas = parent.is_some_and(|p| {
            self.scene
                .ancestors_and_self(p)
                .any(|a| self.scene.has::<umbara_scene::components::Canvas>(a))
        });
        let parent = if what.needs_canvas() && !in_canvas {
            let canvas = hierarchy::Create::Canvas.spawn(
                &mut self.scene,
                parent,
                self.scene_view.camera.pivot,
            );
            self.history.created(&self.scene, canvas);
            Some(canvas)
        } else {
            parent
        };
        let e = what.spawn(&mut self.scene, parent, self.scene_view.camera.pivot);
        // A terrain comes with its data.
        if what == hierarchy::Create::Terrain && self.project.is_some() {
            let root = self.db.root().to_owned();
            let data = crate::terrain_tools::default_data();
            match crate::terrain_tools::create_data(&root, &mut self.scene, e, data) {
                Ok(guid) => {
                    self.refresh_assets();
                    // Its file and .meta belong to this edit: undone, they go too.
                    if let Some(path) = self.db.path(&guid).map(Path::to_owned) {
                        self.history.created_file(&path);
                        self.history.created_file(&umbara_assets::meta_path(&path));
                    }
                }
                Err(err) => {
                    self.console.error(format!("Terrain data: {err}"));
                    self.refresh_assets();
                }
            }
        }
        self.history.created(&self.scene, e);
        if let Some(p) = parent {
            self.hierarchy.expanded.insert(p);
        }
        self.selection.set(Some(e));
    }

    /// The folder the Project panel shows (where "Create Prefab" puts prefabs).
    fn browser_dir(&self) -> PathBuf {
        self.browser
            .current_dir()
            .or_else(|| self.project.as_ref().map(Project::assets))
            .unwrap_or_default()
    }

    /// What edits act on: the selected entities that aren't under another selected one.
    fn tops(&self) -> Vec<Entity> {
        self.selection.tops(&self.scene)
    }

    fn name_for(&self, list: &[Entity]) -> String {
        match list {
            [one] => self.scene.name(*one),
            many => format!("{} Entities", many.len()),
        }
    }

    /// The top of the prefab (or model) instance `e` is a part of, when it's one of the
    /// prefab's own entities below its top: deleted, the instance would bring it back (the
    /// prefab has it).
    fn instance_part_of(&self, e: Entity) -> Option<Entity> {
        let link = self.scene.get::<PrefabLink>(e)?;
        if link.root {
            return None;
        }
        self.scene.ancestors_and_self(e).find(|&a| {
            self.scene
                .get::<PrefabLink>(a)
                .is_some_and(|l| l.root && l.prefab == link.prefab)
        })
    }

    fn delete_selected(&mut self) {
        let mut tops = self.tops();
        // What a prefab instance would bring back stays (outside Play): it says so.
        if self.playing.is_none() {
            let kept: Vec<(Entity, Entity)> = tops
                .iter()
                .filter_map(|&e| self.instance_part_of(e).map(|r| (e, r)))
                .collect();
            for (e, root) in &kept {
                self.console.warn(format!(
                    "{} is part of the instance {} (of its prefab or model): it would come back \
                     when the scene opens again. Turn it off instead (its checkbox), or Unpack \
                     the instance first.",
                    self.scene.name(*e),
                    self.scene.name(*root),
                ));
            }
            tops.retain(|e| !kept.iter().any(|(k, _)| k == e));
        }
        if tops.is_empty() {
            return;
        }
        let label = format!("Delete {}", self.name_for(&tops));
        for &e in &tops {
            self.history.touch_tree(&self.scene, e);
            self.scene.despawn(e);
        }
        self.history.label(label);
        self.selection.clear();
    }

    fn duplicate_selected(&mut self) {
        let tops = self.tops();
        if tops.is_empty() {
            return;
        }
        let label = format!("Duplicate {}", self.name_for(&tops));
        let mut copies = Vec::new();
        for &e in &tops {
            if let Some(copy) = self.scene.duplicate(e) {
                self.history.created(&self.scene, copy);
                copies.push(copy);
            }
        }
        self.history.label(label);
        self.selection.set_all(copies);
    }

    /// Copies the selection (and what's under it): kept here for Paste, and put on the
    /// system's clipboard as text, so another scene, project or editor window can paste it.
    fn copy_selected(&mut self, ctx: &egui::Context) {
        let tops = self.tops();
        if tops.is_empty() {
            return;
        }
        let data = self.scene.copy(&tops);
        if let Some(text) = entities_text(&data) {
            ctx.copy_text(text);
        }
        self.clipboard = Some(data);
    }

    fn cut_selected(&mut self, ctx: &egui::Context) {
        self.copy_selected(ctx);
        self.delete_selected();
    }

    /// Ctrl+V: after the active entity, among its siblings (or at the end). Ctrl+Shift+V: as
    /// its children.
    fn paste(&mut self, as_child: bool) {
        let Some(clip) = self.clipboard.clone() else {
            return;
        };
        let primary = self.selection.primary();
        let (parent, index) = match (primary, as_child) {
            (Some(p), true) => (Some(p), None),
            (Some(p), false) => {
                let parent = self.scene.parent(p);
                let siblings = match parent {
                    Some(q) => self.scene.children(q),
                    None => self.scene.roots().to_vec(),
                };
                (parent, siblings.iter().position(|&s| s == p).map(|i| i + 1))
            }
            (None, _) => (None, None),
        };
        let pasted = self.scene.paste(&clip, parent, index);
        for &e in &pasted {
            self.history.created(&self.scene, e);
        }
        if let Some(p) = parent {
            self.hierarchy.expanded.insert(p);
        }
        self.history
            .label(format!("Paste {}", self.name_for(&pasted)));
        self.selection.set_all(pasted);
    }

    /// Alt+Shift+A: switches the selection off (or on, if the active entity is off).
    fn toggle_active(&mut self) {
        let Some(p) = self.selection.primary() else {
            return;
        };
        let on = !self.scene.is_active(p);
        for e in self.selection.as_slice().to_vec() {
            self.scene.set_active(e, on);
        }
    }

    fn frame_entities(&mut self, list: &[Entity]) {
        let graphics = self.graphics_settings();
        let mut assets = Assets {
            db: &self.db,
            cache: &mut self.cache,
            graphics: &graphics,
        };
        self.scene_view.frame(&self.scene, list, &mut assets);
        self.center = Center::Scene;
    }

    fn frame(&mut self, e: Entity) {
        self.frame_entities(&[e]);
    }

    /// Notes where the Scene view's camera is in the open scene (for when it opens again).
    fn remember_scene_view(&self) {
        if let (Some(project), Some(path)) = (&self.project, &self.scene_path) {
            project.set_scene_view(path, self.scene_view.camera);
        }
    }

    /// The Scene view as it was left in the scene at `path`; one opened for the first time
    /// shows all it draws.
    fn restore_scene_view(&mut self, path: &Path) {
        self.scene_view.follow = false;
        let kept = self.project.as_ref().and_then(|p| p.scene_view(path));
        if let Some(camera) = kept {
            self.scene_view.camera = camera;
            return;
        }
        let drawn: Vec<Entity> = self
            .scene
            .walk()
            .into_iter()
            .filter(|&e| {
                self.scene.has::<MeshRenderer>(e)
                    || self.scene.has::<umbara_scene::components::Terrain>(e)
            })
            .collect();
        let list = if drawn.is_empty() {
            self.scene.roots().to_vec()
        } else {
            drawn
        };
        let center = self.center;
        let two_d = self.scene_view.camera.two_d;
        self.scene_view.camera = crate::viewport::EditorCamera {
            two_d,
            ..Default::default()
        };
        self.frame_entities(&list);
        self.center = center;
    }

    /// What uses the asset at `path` (or the assets in a folder): other assets, and entities
    /// of the open scene (as it is now, saved or not).
    fn find_references(&self, path: &Path, deleting: bool) -> References {
        let guids = self.db.guids_under(path);
        let mut assets = self.db.references(&guids);
        // Terrains' data, naming their layers' pictures in its (binary) header.
        for a in self.db.of_kind(umbara_assets::AssetKind::TerrainData) {
            let uses = std::fs::read(&a.path)
                .ok()
                .and_then(|b| umbara_scene::terrain::TerrainData::from_bytes(&b).ok())
                .is_some_and(|t| t.layers.iter().any(|l| guids.contains(&l.texture.0)));
            if uses && !guids.contains(&a.guid) {
                assets.push(a.path.clone());
            }
        }
        // The open scene's settings (its sky, sun cookie, lightmap), saved or not.
        let settings = ron::to_string(&self.scene.settings).unwrap_or_default();
        if let Some(scene) = &self.scene_path
            && guids
                .iter()
                .any(|g| !g.is_empty() && settings.contains(g.as_str()))
            && !assets.contains(scene)
        {
            assets.push(scene.clone());
        }
        let data = self.scene.to_data();
        let entities = data
            .entities
            .iter()
            .filter(|ed| {
                let text = ron::to_string(&ed.components).unwrap_or_default();
                guids.iter().any(|g| text.contains(g.as_str()))
            })
            .filter_map(|ed| self.scene.entity(ed.id))
            .collect();
        References {
            path: path.to_owned(),
            assets,
            entities,
            deleting,
        }
    }

    /// Delete in the Project panel: at once if nothing uses it, else after asking (a window
    /// listing what does).
    pub fn request_delete(&mut self, path: &Path) {
        let found = self.find_references(path, true);
        if found.assets.is_empty() && found.entities.is_empty() {
            self.delete_asset(path);
        } else {
            self.references = Some(found);
        }
    }

    /// The asset whose references are shown, and whether it's waiting to be deleted.
    pub fn shown_references(&self) -> Option<(&Path, usize, bool)> {
        self.references.as_ref().map(|r| {
            (
                r.path.as_path(),
                r.assets.len() + r.entities.len(),
                r.deleting,
            )
        })
    }

    /// Moves an asset (or a folder) to the trash, from the Project panel.
    fn delete_asset(&mut self, path: &Path) {
        match self.browser.delete(path) {
            project_browser::Action::Info(s) => {
                self.console.info(s);
                self.forget_deleted(path);
                self.refresh_assets();
            }
            project_browser::Action::Error(e) => self.console.error(e),
            _ => {}
        }
    }

    /// A file or folder renamed or moved in the Project panel (`from` is now `to`): what the
    /// editor has open there follows it (the scene, the one prefab mode goes back to, the
    /// asset the Inspector shows).
    fn follow_move(&mut self, from: &Path, to: &Path) {
        let moved = |p: &Path| -> Option<PathBuf> {
            let rest = p.strip_prefix(from).ok()?;
            Some(if rest.as_os_str().is_empty() {
                to.to_owned()
            } else {
                to.join(rest)
            })
        };
        if let Some(p) = self.scene_path.as_deref().and_then(moved) {
            // A scene is named after its file.
            self.scene.name = Self::scene_name(&p);
            if AssetKind::of(&p) == AssetKind::Scene
                && let Some(project) = &self.project
            {
                project.set_last_scene(&p);
            }
            self.scene_path = Some(p);
        }
        if let Some(p) = self.prefab_return.as_deref().and_then(moved) {
            self.prefab_return = Some(p);
        }
        if let Some(p) = self.inspected_asset.as_deref().and_then(moved) {
            self.inspected_asset = Some(p);
        }
        // The editors with a file open, and undo's files: where they went (they wrote the old
        // place again, a copy with a new GUID that nothing referred to).
        self.input_editor.follow_move(&moved);
        self.graph_editor.follow_move(&moved);
        self.script_graph.follow_move(&moved);
        self.animator_graph.follow_move(&moved);
        self.history.follow_move(&moved);
    }

    /// A file or folder moved to the trash: the open scene, if it was there, is left without
    /// a file (unsaved: Save asks where); nothing goes back to a scene that went.
    fn forget_deleted(&mut self, path: &Path) {
        if self
            .scene_path
            .as_deref()
            .is_some_and(|p| p.starts_with(path))
        {
            self.scene_path = None;
            // No history version is this one: the scene shows as unsaved.
            self.saved_version = u64::MAX;
        }
        if self
            .prefab_return
            .as_deref()
            .is_some_and(|p| p.starts_with(path))
        {
            self.prefab_return = None;
        }
        if self
            .inspected_asset
            .as_deref()
            .is_some_and(|p| p.starts_with(path))
        {
            self.inspected_asset = None;
        }
        self.input_editor.forget_deleted(path);
        self.graph_editor.forget_deleted(path);
        self.script_graph.forget_deleted(path);
        self.animator_graph.forget_deleted(path);
        // Undo doesn't bring them back (with new GUIDs, what used them still missing them).
        self.history.forget_files_under(path);
    }

    /// The References window: what uses an asset. Before a delete, it asks.
    fn references_ui(&mut self, ctx: &egui::Context) {
        let Some(r) = &self.references else {
            return;
        };
        let t = Tokens::get(ctx);
        let name = r
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let root = self.db.root().to_owned();
        let mut close = false;
        let mut delete = false;
        let mut ping: Option<PathBuf> = None;
        let mut select: Option<Entity> = None;
        let title = if r.deleting {
            format!("Delete {name}?")
        } else {
            format!("References to {name}")
        };
        let mut open = true;
        egui::Window::new(title.clone())
            .id(egui::Id::new("asset-references"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                let n = r.assets.len() + r.entities.len();
                let what = if n == 0 {
                    "Nothing in the project uses it.".to_owned()
                } else if r.deleting {
                    format!(
                        "It's used by {n} {}: they'd lose it (shown as Missing).",
                        if n == 1 { "thing" } else { "things" }
                    )
                } else {
                    format!("Used by {n}:")
                };
                ui.label(what);
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for p in &r.assets {
                            let shown = p
                                .strip_prefix(&root)
                                .unwrap_or(p)
                                .to_string_lossy()
                                .replace('\\', "/");
                            let file = p
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let (icon, tint) = crate::project_browser::file_icon(&file, &t);
                            if icons::text_button_with_icon(
                                ui,
                                icon,
                                tint,
                                &format!("Assets/{shown}"),
                            )
                            .clicked()
                            {
                                ping = Some(p.clone());
                            }
                        }
                        for &e in &r.entities {
                            let label = format!("{} (in the open scene)", self.scene.name(e));
                            if icons::text_button_with_icon(ui, "box", t.icon, &label).clicked() {
                                select = Some(e);
                            }
                        }
                    });
                if r.deleting {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Delete Anyway").clicked() {
                            delete = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
            });
        crate::widgets::close_hover(ctx, egui::Id::new("asset-references"));
        let target = r.path.clone();
        if let Some(p) = ping {
            self.browser.ping(&p);
            self.bottom = Bottom::Project;
            self.show_area(Area::Bottom);
        }
        if let Some(e) = select {
            self.selection.set(Some(e));
        }
        if delete {
            self.references = None;
            self.delete_asset(&target);
            return;
        }
        if close || !open {
            self.references = None;
        }
    }

    /// Quick Open / the Command Palette, while open: what it finds, and what picking does.
    fn quick_open(&mut self, ctx: &egui::Context) {
        if !self.palette.open {
            self.quick_open_entries = None;
            return;
        }
        // Made again only when the assets or the scene's entities change.
        let version = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (self.db.revision(), self.scene.structure()).hash(&mut h);
            h.finish()
        };
        let entries = match self.quick_open_entries.take() {
            Some((v, e)) if v == version => e,
            _ => self.quick_open_list(ctx),
        };
        let picked = self.palette.ui(ctx, &entries, version);
        self.quick_open_entries = Some((version, entries));
        match picked {
            Some(Found::Command(c)) => self.run_command(ctx, c),
            Some(Found::Entity(e)) => {
                self.selection.set(Some(e));
                self.frame_selected();
            }
            Some(Found::Asset(path)) => match AssetKind::of(&path) {
                AssetKind::Scene => self.guard(Pending::OpenScene(path)),
                AssetKind::Prefab => self.guard(Pending::OpenPrefab(path)),
                AssetKind::Script | AssetKind::Shader => self.open_script(&path, None),
                AssetKind::ShaderGraph => self.open_shader_graph(&path),
                AssetKind::Animator => self.open_animator(&path),
                AssetKind::InputActions => {
                    if let Err(e) = self.input_editor.open(&path) {
                        self.console.error(e);
                    }
                }
                // The rest: shown in the Project panel, and in the Inspector.
                _ => {
                    self.browser.ping(&path);
                    self.bottom = Bottom::Project;
                    self.show_area(Area::Bottom);
                    if crate::asset_inspector::inspects(&path) {
                        self.inspected_asset = Some(path);
                        self.selection.set(None);
                        self.inspector_lock = None;
                    }
                }
            },
            None => {}
        }
    }

    /// What Quick Open searches: commands, assets, the scene's entities.
    fn quick_open_list(&self, ctx: &egui::Context) -> Vec<crate::palette::Entry<Found>> {
        let t = Tokens::get(ctx);
        let km = self.prefs.keymap();
        let mut entries: Vec<crate::palette::Entry<Found>> = Command::ALL
            .iter()
            .filter(|&&c| !matches!(c, Command::RedoAlt | Command::QuickOpen))
            .map(|&c| {
                let keys = km.text(c);
                crate::palette::Entry {
                    title: c.label().to_owned(),
                    detail: if keys.is_empty() {
                        c.group().to_owned()
                    } else {
                        format!("{} · {keys}", c.group())
                    },
                    icon: "chevron-right",
                    tint: None,
                    command: true,
                    value: Found::Command(c),
                }
            })
            .collect();
        let root = self.db.root().to_owned();
        for a in self.db.all() {
            let name = a
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (icon, tint) = crate::project_browser::file_icon(&name, &t);
            let dir = a
                .path
                .parent()
                .and_then(|d| d.strip_prefix(&root).ok())
                .map(|d| d.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            entries.push(crate::palette::Entry {
                title: name,
                detail: if dir.is_empty() {
                    "Assets".into()
                } else {
                    format!("Assets/{dir}")
                },
                icon,
                tint: Some(tint),
                command: false,
                value: Found::Asset(a.path.clone()),
            });
        }
        for e in self.scene.walk() {
            let parent = self
                .scene
                .parent(e)
                .map(|p| self.scene.name(p))
                .unwrap_or_else(|| "Scene".into());
            entries.push(crate::palette::Entry {
                title: self.scene.name(e),
                detail: format!("in {parent}"),
                icon: "box",
                tint: None,
                command: false,
                value: Found::Entity(e),
            });
        }
        entries
    }

    /// A clip showing sprite sheet `guid`'s frames in turn, `fps` a second, beside it: a
    /// texture track for a Mesh Renderer and one for a UI Image (whichever the entity has).
    fn sprite_clip(&mut self, guid: &str, fps: f32) {
        use umbara_scene::animation::{
            AnimationClip, AnimationTrack, Interpolation, KeyValue, Keyframe,
        };
        let Some(info) = self.db.get(guid) else {
            return;
        };
        let (path, frames) = (info.path.clone(), info.texture.frames());
        let step = 1.0 / fps.max(1.0);
        let keys: Vec<Keyframe> = (0..=frames)
            .map(|i| Keyframe {
                time: i as f32 * step,
                // The last frame held for its own time: the clip ends a frame after it starts.
                value: KeyValue::Text(format!("{guid}#f{}", i.min(frames - 1))),
                interpolation: Interpolation::Step,
            })
            .collect();
        let track = |property: &str| AnimationTrack {
            path: String::new(),
            property: property.to_owned(),
            keys: keys.clone(),
        };
        let clip = AnimationClip {
            rest: Vec::new(),
            tracks: vec![track("Mesh Renderer.texture"), track("UI Image.texture")],
            events: Vec::new(),
        };
        let dir = path
            .parent()
            .map_or_else(|| self.db.root().to_owned(), Path::to_owned);
        let stem = path
            .file_stem()
            .map_or_else(|| "Sprite".to_owned(), |s| s.to_string_lossy().into_owned());
        let file = crate::project_browser::unique(&dir, &format!("{stem} Frames"), "uanim");
        match umbara_assets::write_atomic(&file, clip.to_ron()) {
            Ok(()) => {
                self.refresh_assets();
                self.browser.ping(&file);
                self.console.info(format!(
                    "Made {} ({frames} frames, {fps} a second)",
                    file.file_name()
                        .map(|n| n.to_string_lossy())
                        .unwrap_or_default()
                ));
            }
            Err(e) => self.console.error(format!("{}: {e}", file.display())),
        }
    }

    fn frame_selected(&mut self) {
        let tops = self.tops();
        if !tops.is_empty() {
            // Seen in the Scene view: from the Game view (while playing), back to it.
            if self.center == Center::Game {
                self.center = Center::Scene;
            }
            self.scene_view.follow = false;
            self.frame_entities(&tops);
        }
    }

    /// Shift+F: frames the selection and keeps following it.
    fn follow_selected(&mut self) {
        self.frame_selected();
        self.scene_view.follow = !self.selection.is_empty();
    }

    fn move_to_view(&mut self) {
        let tops = self.tops();
        self.scene_view.move_to_view(&mut self.scene, &tops);
    }

    fn align_with_view(&mut self) {
        let tops = self.tops();
        self.scene_view.align_with_view(&mut self.scene, &tops);
    }

    /// Ctrl+1…5, Ctrl+Shift+C: shows an area (out of another one's maximized view).
    fn show_area(&mut self, area: Area) {
        if self.maximized.is_some_and(|m| m != area) {
            self.maximized = None;
        }
    }

    /// Shift+Space: the area under the pointer alone, or everything again.
    fn toggle_maximize(&mut self, ctx: &egui::Context) {
        // Over a graph editor's window: it fills the editor, or goes back.
        if self.script_graph.toggle_maximized(ctx) || self.graph_editor.toggle_maximized(ctx) {
            return;
        }
        if self.maximized.is_some() {
            self.maximized = None;
            return;
        }
        let Some(p) = ctx.pointer_hover_pos() else {
            return;
        };
        self.maximized = self
            .areas
            .iter()
            .find(|(_, r)| r.contains(p))
            .map(|(a, _)| *a);
    }

    /// A model's material (`GUID#matN`) as a material asset of its own, beside the model, and
    /// every renderer that used it switched to it (one undoable action).
    pub fn extract_material(&mut self, r: &str) {
        let Some((guid, part)) = r.split_once('#') else {
            return;
        };
        // Imported now if it was still importing in the background.
        let _ = self.cache.model(&self.db, guid);
        let (Some(data), Some(model_path)) = (
            self.cache.material(&self.db, r),
            self.db.path(guid).map(Path::to_path_buf),
        ) else {
            self.console.error("The material can't be read");
            return;
        };
        let i: usize = part
            .strip_prefix("mat")
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        let mesh = self
            .cache
            .model(&self.db, guid)
            .ok()
            .and_then(|m| m.meshes.get(i).map(|m| m.name.clone()))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Material {i}"));
        let stem = Self::scene_name(&model_path);
        let dir = model_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let clean: String = format!("{stem} {mesh}")
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || " -_".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = (1..)
            .map(|n| {
                dir.join(if n == 1 {
                    format!("{clean}.umat")
                } else {
                    format!("{clean} {n}.umat")
                })
            })
            .find(|p| !p.exists())
            .unwrap_or_else(|| dir.join("Material.umat"));
        let made = data
            .to_ron()
            .and_then(|text| umbara_assets::write_new_asset(&path, &text));
        let new = match made {
            Ok(g) => g,
            Err(e) => {
                self.console.error(e);
                return;
            }
        };
        self.refresh_assets();
        for e in self.scene.walk() {
            if let Some(mut mr) = self.scene.get::<MeshRenderer>(e)
                && mr.material.0 == r
            {
                self.history.touch(&self.scene, e);
                mr.material = umbara_scene::components::MaterialRef::new(&new);
                self.scene.insert(e, mr);
            }
        }
        self.history.label("Extract Material");
        self.console
            .info(format!("Extracted the material to {}", path.display()));
    }

    /// Puts a model in the scene at `at`: an entity for the file, one under it per glTF node.
    fn instantiate_model(&mut self, path: &Path, at: Vec3, parent: Option<Entity>) {
        let Some(guid) = self.db.guid(path).map(str::to_owned) else {
            self.refresh_assets();
            self.console
                .warn(format!("{} isn't imported yet; try again", path.display()));
            return;
        };
        // An instance of the model: it follows the file when it changes.
        let Some(p) = self.load_prefab(&guid) else {
            self.bottom = Bottom::Console;
            return;
        };
        let Some(root) = prefab::instantiate(&mut self.scene, &p, parent, None) else {
            return;
        };
        let mut t = Transform::from_position(at);
        if let Some(p) = parent {
            t.position = self.scene.global_matrix(p).inverse().transform_point3(at);
        }
        self.scene.set_transform(root, t);
        self.history.created(&self.scene, root);
        self.history.label(format!("Add {}", self.scene.name(root)));
        self.selection.set(Some(root));
    }

    /// An asset dropped on the scene (at a point) or on an entity.
    fn drop_asset(
        &mut self,
        path: &Path,
        at: Vec3,
        up: Vec3,
        on: Option<Entity>,
        parent: Option<Entity>,
    ) {
        if self.db.guid(path).is_none() {
            self.refresh_assets();
        }
        let guid = self.db.guid(path).map(str::to_owned);
        match (AssetKind::of(path), guid, on) {
            (AssetKind::Model | AssetKind::Prefab, _, _) => {
                if AssetKind::of(path) == AssetKind::Model {
                    self.instantiate_model(path, at, parent);
                } else {
                    self.instantiate_prefab(path, at, parent);
                }
                // Standing on the surface it was dropped on.
                if up.dot(Vec3::Y) < 0.999
                    && parent.is_none()
                    && let Some(root) = self.selection.primary()
                {
                    let mut t = self.scene.transform(root);
                    t.rotation =
                        Quat::from_rotation_arc(Vec3::Y, up.normalize_or(Vec3::Y)) * t.rotation;
                    self.scene.set_transform(root, t);
                }
            }
            (AssetKind::Scene, _, _) => self.guard(Pending::OpenScene(path.to_owned())),
            (AssetKind::Script | AssetKind::WasmModule, Some(guid), Some(e)) => {
                self.history.touch(&self.scene, e);
                inspector::add_script(&mut self.scene, e, &guid);
                self.selection.set(Some(e));
            }
            (AssetKind::Texture, Some(guid), Some(e)) => {
                if let Some(mut mr) = self.scene.get::<MeshRenderer>(e) {
                    self.history.touch(&self.scene, e);
                    mr.texture = TextureRef::new(guid);
                    self.scene.insert(e, mr);
                    self.selection.set(Some(e));
                }
            }
            // A material: the renderer's (or the decal's) it's dropped on.
            (AssetKind::Material, Some(guid), Some(e)) => {
                if let Some(mut mr) = self.scene.get::<MeshRenderer>(e) {
                    self.history.touch(&self.scene, e);
                    mr.material = umbara_scene::components::MaterialRef::new(&guid);
                    self.scene.insert(e, mr);
                    self.history.label("Assign Material");
                    self.selection.set(Some(e));
                } else if let Some(mut d) = self.scene.get::<umbara_scene::decal::Decal>(e) {
                    self.history.touch(&self.scene, e);
                    d.material = umbara_scene::components::MaterialRef::new(&guid);
                    self.scene.insert(e, d);
                    self.history.label("Assign Material");
                    self.selection.set(Some(e));
                } else {
                    self.console
                        .info("Drop a material onto something with a Mesh Renderer");
                }
            }
            (AssetKind::Script | AssetKind::Texture | AssetKind::Material, _, None) => {
                self.console
                    .info("Drop scripts, textures and materials onto an entity");
            }
            _ => {}
        }
    }

    // ---- Building ----

    /// Builds the game as File > Build Settings says, and runs it if `run`.
    /// Starts a build on a thread of its own (the editor stays usable; the Build window
    /// shows its progress and can cancel it). What it made is reported when it ends.
    fn build_game(&mut self, run: bool) {
        if self.build_job.is_some() {
            return;
        }
        match self.start_build(run) {
            Ok(job) => {
                self.console.info(format!("Building {}…", job.name));
                self.build.last = None;
                self.build_job = Some(job);
            }
            Err(e) => {
                self.console.error(format!("Build failed: {e}"));
                self.bottom = Bottom::Console;
                self.build.last = Some(Err(e));
            }
        }
    }

    /// The window over everything while the game builds (see
    /// [`build_window::progress_modal`]); its Cancel stops the build.
    fn build_progress(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.build_job else {
            return;
        };
        let b = build_window::Building {
            name: &job.name,
            progress: &job.progress,
        };
        if build_window::progress_modal(ctx, &b) {
            job.progress
                .cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The build in progress, once it's done: its report, and the game run if asked.
    fn poll_build(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.build_job else {
            return;
        };
        if !job.thread.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let Some(job) = self.build_job.take() else {
            return;
        };
        let result = job
            .thread
            .join()
            .unwrap_or_else(|_| Err("the build stopped unexpectedly".to_owned()));
        let result = result.and_then(|built| {
            for note in &built.notes {
                self.console.warn(note.clone());
            }
            // What the pak holds: the total, each kind's share, the largest assets.
            self.console.info(built.report.lines().join("\n"));
            let size = if built.pak_size < 1 << 20 {
                format!("{} KB", built.pak_size.div_ceil(1024))
            } else {
                format!("{:.1} MB", built.pak_size as f64 / f64::from(1 << 20))
            };
            let text = format!(
                "Built {} for {} in {:.1} s ({size} of assets)",
                job.name,
                job.platform.label(),
                job.started.elapsed().as_secs_f32(),
            );
            if job.run && job.platform == umbara_runtime::export::Platform::Web {
                // In the browser, from a server on this computer.
                let server = match self.web_server.take() {
                    Some(s) => s,
                    None => crate::web_server::WebServer::start(built.output.clone())?,
                };
                server.serve(built.output.clone());
                open::that(server.url()).map_err(|e| format!("{}: {e}", server.url()))?;
                self.console
                    .info(format!("{} is playing at {}", job.name, server.url()));
                self.web_server = Some(server);
            } else if job.run {
                std::process::Command::new(&built.exe)
                    .current_dir(built.exe.parent().unwrap_or(&built.output))
                    .spawn()
                    .map_err(|e| format!("{}: {e}", built.exe.display()))?;
            }
            Ok((text, built.output))
        });
        match &result {
            Ok((text, _)) => self.console.info(text.clone()),
            Err(e) => {
                self.console.error(format!("Build failed: {e}"));
                self.bottom = Bottom::Console;
            }
        }
        self.build.last = Some(result);
    }

    fn start_build(&mut self, run: bool) -> Result<BuildJob, String> {
        if self.playing.is_some() {
            return Err("Stop the game first".to_owned());
        }
        // The open scene is built as it is on disk: save it first.
        if self.dirty() && self.scene_path.is_some() && !self.save_scene() {
            return Err("The open scene couldn't be saved".to_owned());
        }
        self.refresh_assets();
        let settings = build_window::Settings {
            input: self.input_actions().to_ron()?,
            graphics: self.graphics_settings().to_toml(),
            physics: self.physics_settings().to_toml(),
        };
        let open_scene = self
            .scene_path
            .as_deref()
            .filter(|p| AssetKind::of(p) == AssetKind::Scene)
            .and_then(|p| self.db.guid(p))
            .map(str::to_owned);
        let Some(project) = &self.project else {
            return Err("No project is open".to_owned());
        };
        let build_window::Plan {
            name,
            manifest,
            platform,
            template,
            output: out,
        } = build_window::plan(project, settings, open_scene)?;
        // The thread reads the project on its own (its asset database, the same cache).
        let assets = project.assets();
        let cache = project.root.join(crate::project::LIBRARY).join("Imported");
        let progress = std::sync::Arc::new(umbara_runtime::export::Progress::default());
        let p = progress.clone();
        let thread = std::thread::Builder::new()
            .name("build".to_owned())
            .spawn(move || {
                let (mut db, _) = AssetDb::open(&assets);
                db.set_import_cache(Some(cache));
                umbara_runtime::export::export_with(&db, manifest, platform, &template, &out, &p)
            })
            .map_err(|e| e.to_string())?;
        Ok(BuildJob {
            thread,
            progress,
            run,
            name,
            platform,
            started: Instant::now(),
        })
    }

    /// The editor's shortcuts (Ctrl is Cmd on macOS).
    fn shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let flying = ctx.input(|i| i.pointer.secondary_down());
        let keymap = self.prefs.keymap();
        let fired = ctx.input(|i| keymap.fired(i));
        let elsewhere = self.keys_elsewhere(ctx);
        let project_keys = self.focus == Area::Bottom && self.bottom == Bottom::Project;
        // Entities copied as text (by this editor or another) are what Ctrl+V pastes.
        if !typing {
            let pasted = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(text) => entities_of_text(text),
                    _ => None,
                })
            });
            if let Some(data) = pasted {
                self.clipboard = Some(data);
            }
        }
        for c in fired {
            // The play controls work even while the game has the keyboard or a field is
            // being typed in; the rest wait.
            let play = matches!(c, Command::Play | Command::Pause | Command::Step);
            if !play && (typing || flying) {
                continue;
            }
            // A window or panel with its own selection (the Animation timeline's keys, a
            // shader graph's nodes) keeps Delete, Copy and the like to itself.
            if elsewhere && scene_selection_command(c) {
                continue;
            }
            // The Project panel's keys are its files' (it selects them all with Ctrl+A): the
            // scene's selection isn't copied, cut, hidden or framed from there. Pasting
            // entities still works (the panel pastes nothing of its own).
            if project_keys
                && scene_selection_command(c)
                && !matches!(c, Command::Paste | Command::PasteAsChild)
            {
                continue;
            }
            self.run_command(ctx, c);
        }
    }

    /// Whether the keyboard is meant for something other than the scene: a floating window
    /// under the pointer, or the Animation panel in use.
    fn keys_elsewhere(&self, ctx: &egui::Context) -> bool {
        let over_window = ctx
            .input(|i| i.pointer.hover_pos())
            .and_then(|p| ctx.layer_id_at(p))
            .is_some_and(|l| l.order == egui::Order::Middle);
        over_window
            || (self.focus == Area::Bottom && self.bottom == Bottom::Animation)
            || (self.focus == Area::Center && self.center == Center::Animator)
    }

    /// Does what a shortcut (or a menu) asks.
    fn run_command(&mut self, ctx: &egui::Context, c: Command) {
        let editing = self.playing.is_none();
        let project_keys = self.focus == Area::Bottom && self.bottom == Bottom::Project;
        // While the game has the keyboard (Play, or a click on the Game view), keys without
        // Ctrl are the game's; anywhere else they're the editor's, playing or not.
        let plain = self.prefs.keymap().get(c).is_some_and(|k| !k.ctrl);
        if self.game_focus && plain && c != Command::Maximize {
            return;
        }
        match c {
            Command::Play => {
                if self.playing.is_some() {
                    self.stop();
                } else {
                    self.play();
                }
            }
            Command::Pause => self.toggle_pause(),
            Command::Step => self.step(),
            Command::NewScene => self.guard(Pending::NewScene),
            Command::OpenScene => self.pick_scene(),
            Command::Save => {
                self.save_scene();
            }
            Command::SaveAs => {
                self.save_scene_as();
            }
            Command::BuildSettings => self.build.open = true,
            Command::BuildAndRun => self.build_game(true),
            Command::Undo => self.undo(),
            Command::Redo | Command::RedoAlt => self.redo(),
            Command::Refresh => self.refresh_assets(),
            Command::Preferences => self.prefs_window.open = true,
            Command::QuickOpen => self.palette.show(""),
            Command::Palette => self.palette.show(">"),
            Command::WindowScene => {
                self.center = Center::Scene;
                self.show_area(Area::Center);
            }
            Command::WindowGame => {
                self.center = Center::Game;
                self.show_area(Area::Center);
            }
            Command::WindowInspector => self.show_area(Area::Inspector),
            Command::WindowHierarchy => self.show_area(Area::Hierarchy),
            Command::WindowProject => {
                self.bottom = Bottom::Project;
                self.show_area(Area::Bottom);
            }
            Command::WindowConsole => {
                self.bottom = Bottom::Console;
                self.show_area(Area::Bottom);
            }
            Command::Maximize => self.toggle_maximize(ctx),
            // Looking around and choosing what to look at work while playing too.
            Command::SelectAll => self.selection.set_all(self.scene.walk()),
            Command::Frame => self.frame_selected(),
            Command::Follow => self.follow_selected(),
            Command::Toggle2D => self.scene_view.toggle_2d(),
            Command::Hide | Command::Isolate | Command::TogglePickable => {
                let ids: Vec<EntityId> = self.tops().iter().map(|&e| self.scene.id(e)).collect();
                match c {
                    Command::Hide => self.vis.toggle_hidden(&ids),
                    Command::Isolate => self.vis.toggle_isolation(&ids),
                    _ => self.vis.toggle_pickable(&ids),
                }
            }
            _ if !editing => {}
            Command::CreateEmpty => self.create(hierarchy::Create::Empty, None),
            Command::CreateEmptyChild => {
                let parent = self.selection.primary();
                self.create(hierarchy::Create::Empty, parent);
            }
            Command::ToggleActive => self.toggle_active(),
            // The Project panel has its own Ctrl+D, Delete and F2.
            Command::Duplicate if project_keys => {}
            Command::Duplicate => self.duplicate_selected(),
            Command::Copy => self.copy_selected(ctx),
            Command::Cut => self.cut_selected(ctx),
            Command::Paste => self.paste(false),
            Command::PasteAsChild => self.paste(true),
            Command::MoveToView => self.move_to_view(),
            Command::AlignWithView => self.align_with_view(),
            Command::ToolView => self.tool = Tool::Hand,
            Command::ToolMove => self.tool = Tool::Move,
            Command::ToolRotate => self.tool = Tool::Rotate,
            Command::ToolScale => self.tool = Tool::Scale,
            Command::ToolTransform => self.tool = Tool::Transform,
            Command::TogglePivot => {
                let o = &mut self.scene_view.options;
                o.pivot = match o.pivot {
                    PivotMode::Pivot => PivotMode::Center,
                    PivotMode::Center => PivotMode::Pivot,
                };
            }
            Command::ToggleSpace => {
                let o = &mut self.scene_view.options;
                o.space = match o.space {
                    Space::Global => Space::Local,
                    Space::Local => Space::Global,
                };
            }
            Command::Delete if project_keys => {}
            Command::Delete => self.delete_selected(),
            Command::Rename if project_keys => {}
            Command::Rename => {
                if let Some(e) = self.selection.primary() {
                    self.hierarchy.renaming = Some((e, self.scene.name(e)));
                }
            }
        }
    }

    // ---- Panels ----

    fn menu_bar(&mut self, ui: &mut Ui) {
        let km = self.prefs.keymap();
        let config = egui::containers::menu::MenuConfig::new().style(theme::menu_style);
        egui::MenuBar::new()
            .config(config)
            .style(theme::menu_bar_style)
            .ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui
                        .add(
                            egui::Button::new("New Scene")
                                .shortcut_text(km.text(Command::NewScene)),
                        )
                        .clicked()
                    {
                        self.guard(Pending::NewScene);
                    }
                    if ui
                        .add(
                            egui::Button::new("Open Scene…")
                                .shortcut_text(km.text(Command::OpenScene)),
                        )
                        .clicked()
                    {
                        self.pick_scene();
                    }
                    if ui
                        .add(egui::Button::new("Save").shortcut_text(km.text(Command::Save)))
                        .clicked()
                    {
                        self.save_scene();
                    }
                    if ui
                        .add(egui::Button::new("Save As…").shortcut_text(km.text(Command::SaveAs)))
                        .clicked()
                    {
                        self.save_scene_as();
                    }
                    ui.separator();
                    if ui
                        .add(
                            egui::Button::new("Build Settings…")
                                .shortcut_text(km.text(Command::BuildSettings)),
                        )
                        .clicked()
                    {
                        self.build.open = true;
                    }
                    if ui
                        .add(
                            egui::Button::new("Build And Run")
                                .shortcut_text(km.text(Command::BuildAndRun)),
                        )
                        .clicked()
                    {
                        self.build_game(true);
                    }
                    ui.separator();
                    if ui.button("New Project…").clicked() {
                        self.start_new_project();
                    }
                    if ui.button("Open Project…").clicked() {
                        self.pick_project();
                    }
                    let recent = self.recent.clone();
                    ui.add_enabled_ui(!recent.is_empty(), |ui| {
                        ui.menu_button("Open Recent", |ui| {
                            for path in &recent {
                                if ui.button(path.display().to_string()).clicked() {
                                    self.guard(Pending::OpenProject(path.clone()));
                                }
                            }
                        });
                    });
                    if ui.button("Close Project").clicked() {
                        self.guard(Pending::CloseProject);
                    }
                    ui.separator();
                    if ui.button("Exit").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("Edit", |ui| {
                    let editing = self.playing.is_none();
                    let undo = self
                        .history
                        .undo_actions()
                        .next_back()
                        .map_or_else(|| "Undo".to_owned(), |a| format!("Undo {}", a.label));
                    let redo = self
                        .history
                        .redo_actions()
                        .next()
                        .map_or_else(|| "Redo".to_owned(), |a| format!("Redo {}", a.label));
                    if ui
                        .add_enabled(
                            self.history.can_undo(),
                            egui::Button::new(undo).shortcut_text(km.text(Command::Undo)),
                        )
                        .clicked()
                    {
                        self.undo();
                    }
                    if ui
                        .add_enabled(
                            self.history.can_redo(),
                            egui::Button::new(redo).shortcut_text(km.text(Command::Redo)),
                        )
                        .clicked()
                    {
                        self.redo();
                    }
                    if ui.button("Undo History").clicked() {
                        self.history_window = true;
                    }
                    if ui.button("Project Settings…").clicked() {
                        self.project_settings = true;
                    }
                    if ui
                        .add(
                            egui::Button::new("Preferences…")
                                .shortcut_text(km.text(Command::Preferences)),
                        )
                        .clicked()
                    {
                        self.prefs_window.open = true;
                    }
                    ui.separator();
                    let some = editing && !self.selection.is_empty();
                    let item = |ui: &mut Ui, on: bool, label: &str, keys: &str| {
                        ui.add_enabled(on, egui::Button::new(label).shortcut_text(keys))
                            .clicked()
                    };
                    if item(ui, some, "Cut", &km.text(Command::Cut)) {
                        self.cut_selected(ui.ctx());
                    }
                    if item(ui, some, "Copy", &km.text(Command::Copy)) {
                        self.copy_selected(ui.ctx());
                    }
                    let can_paste = editing && self.clipboard.is_some();
                    if item(ui, can_paste, "Paste", &km.text(Command::Paste)) {
                        self.paste(false);
                    }
                    if item(
                        ui,
                        can_paste,
                        "Paste As Child",
                        &km.text(Command::PasteAsChild),
                    ) {
                        self.paste(true);
                    }
                    ui.separator();
                    if item(ui, some, "Duplicate", &km.text(Command::Duplicate)) {
                        self.duplicate_selected();
                    }
                    if item(ui, some, "Delete", &km.text(Command::Delete)) {
                        self.delete_selected();
                    }
                    if item(ui, true, "Select All", &km.text(Command::SelectAll)) {
                        self.selection.set_all(self.scene.walk());
                    }
                    ui.separator();
                    if item(ui, true, "Quick Open…", &km.text(Command::QuickOpen)) {
                        self.palette.show("");
                    }
                    if item(ui, true, "Command Palette…", &km.text(Command::Palette)) {
                        self.palette.show(">");
                    }
                    ui.separator();
                    let any = !self.selection.is_empty();
                    if item(ui, any, "Frame Selected", &km.text(Command::Frame)) {
                        self.frame_selected();
                    }
                    if item(ui, any, "Lock View to Selected", &km.text(Command::Follow)) {
                        self.follow_selected();
                    }
                    ui.separator();
                    let label = if self.playing.is_none() {
                        "Play"
                    } else {
                        "Stop"
                    };
                    if item(ui, true, label, &km.text(Command::Play)) {
                        if self.playing.is_some() {
                            self.stop();
                        } else {
                            self.play();
                        }
                    }
                    if item(
                        ui,
                        self.playing.is_some(),
                        "Pause",
                        &km.text(Command::Pause),
                    ) {
                        self.toggle_pause();
                    }
                    if item(ui, true, "Step", &km.text(Command::Step)) {
                        self.step();
                    }
                });
                ui.menu_button("Assets", |ui| {
                    if ui
                        .add(egui::Button::new("Refresh").shortcut_text(km.text(Command::Refresh)))
                        .clicked()
                    {
                        self.refresh_assets();
                    }
                    if ui.button("Open Script Project").clicked() {
                        self.open_script_project();
                    }
                    ui.separator();
                    if ui.button("Import Package…").clicked() {
                        self.import_package();
                    }
                    if ui
                        .button("Export Package…")
                        .on_hover_text(
                            "The files and folders selected in the Project panel, as a .umbarapkg",
                        )
                        .clicked()
                    {
                        let picked = self.browser.selection();
                        self.export_package(&picked);
                    }
                    if ui.button("PKG Manager").clicked() {
                        self.open_packages_tab();
                    }
                    ui.separator();
                    if ui
                        .button("Set Up Git Merging")
                        .on_hover_text(
                            "Git merges scenes and prefabs entity by entity, through Umbara",
                        )
                        .clicked()
                    {
                        self.set_up_git_merging();
                    }
                    if ui.button("Open Project Folder").clicked()
                        && let Some(p) = &self.project
                        && let Err(e) = open::that_detached(&p.root)
                    {
                        self.console.error(format!("{}: {e}", p.root.display()));
                    }
                });
                ui.menu_button("Entity", |ui| {
                    let editing = self.playing.is_none();
                    let some = editing && !self.selection.is_empty();
                    let mut picked = None;
                    hierarchy::create_menu(ui, &mut picked);
                    if let Some(c) = picked {
                        self.create(c, None);
                    }
                    if ui
                        .add_enabled(
                            some,
                            egui::Button::new("Create Empty Child")
                                .shortcut_text(km.text(Command::CreateEmptyChild)),
                        )
                        .clicked()
                    {
                        let parent = self.selection.primary();
                        self.create(hierarchy::Create::Empty, parent);
                    }
                    ui.separator();
                    let item = |ui: &mut Ui, label: &str, keys: &str| {
                        ui.add_enabled(some, egui::Button::new(label).shortcut_text(keys))
                            .clicked()
                    };
                    if item(ui, "Toggle Active State", &km.text(Command::ToggleActive)) {
                        self.toggle_active();
                    }
                    if item(ui, "Move To View", &km.text(Command::MoveToView)) {
                        self.move_to_view();
                    }
                    if item(ui, "Align With View", &km.text(Command::AlignWithView)) {
                        self.align_with_view();
                    }
                    ui.separator();
                    let meshes = editing
                        && self
                            .selection
                            .as_slice()
                            .iter()
                            .any(|&e| self.scene.get::<MeshRenderer>(e).is_some());
                    if ui
                        .add_enabled(meshes, egui::Button::new("Generate LODs"))
                        .on_hover_text("Three levels of detail for the selected meshes, simplified")
                        .clicked()
                    {
                        self.generate_lods();
                    }
                });
                ui.menu_button("Window", |ui| {
                    ui.menu_button("Theme", |ui| {
                        for kind in ThemeKind::ALL {
                            if ui.radio(self.theme == kind, kind.label()).clicked() {
                                self.set_theme(ui.ctx(), kind);
                            }
                        }
                    });
                    ui.separator();
                    let item = |ui: &mut Ui, label: &str, keys: &str| {
                        ui.add(egui::Button::new(label).shortcut_text(keys))
                            .clicked()
                    };
                    if item(ui, "Scene", &km.text(Command::WindowScene)) {
                        self.center = Center::Scene;
                        self.show_area(Area::Center);
                    }
                    if item(ui, "Game", &km.text(Command::WindowGame)) {
                        self.center = Center::Game;
                        self.show_area(Area::Center);
                    }
                    if item(ui, "Inspector", &km.text(Command::WindowInspector)) {
                        self.show_area(Area::Inspector);
                    }
                    if item(ui, "Hierarchy", &km.text(Command::WindowHierarchy)) {
                        self.show_area(Area::Hierarchy);
                    }
                    if item(ui, "Project", &km.text(Command::WindowProject)) {
                        self.bottom = Bottom::Project;
                        self.show_area(Area::Bottom);
                    }
                    if item(ui, "Console", &km.text(Command::WindowConsole)) {
                        self.bottom = Bottom::Console;
                        self.show_area(Area::Bottom);
                    }
                    if item(ui, "Profiler", "") {
                        self.open_bottom_tab(Bottom::Profiler);
                    }
                    if item(ui, "Animation", "") {
                        self.open_bottom_tab(Bottom::Animation);
                    }
                    if item(ui, "PKG Manager", "") {
                        self.open_packages_tab();
                    }
                    if item(ui, "Animator", "") {
                        self.open_animator_window();
                    }
                    ui.separator();
                    if item(ui, "Lighting", "") {
                        self.open_lighting();
                    }
                    if item(ui, "Occlusion Culling", "") {
                        self.open_occlusion();
                    }
                    if item(ui, "Navigation", "") {
                        self.open_navigation();
                    }
                    if item(ui, "Impostor Generator", "") {
                        self.open_impostor_generator();
                    }
                    ui.separator();
                    let label = if self.maximized.is_some() {
                        "Restore Panels"
                    } else {
                        "Maximize Scene View"
                    };
                    if item(ui, label, &km.text(Command::Maximize)) {
                        self.maximized = match self.maximized {
                            Some(_) => None,
                            None => Some(Area::Center),
                        };
                    }
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("Documentation").clicked()
                        && let Err(e) = crate::docs::open()
                    {
                        self.console
                            .error(format!("The documentation couldn't open: {e}"));
                    }
                    if ui.button("About Umbara").clicked() {
                        self.about = true;
                    }
                });
            });
    }

    /// The window's toolbar: the play controls, in the middle of the window. Its sides are
    /// free for what comes later.
    fn toolbar(&mut self, ui: &mut Ui) {
        let full = ui.max_rect();
        let center =
            egui::Rect::from_center_size(full.center(), vec2(110.0, widgets::TOOL_GROUP_H));
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(center)
                .layout(Layout::left_to_right(Align::Center)),
        );
        widgets::tool_group(&mut child, |ui| {
            let playing = self.playing.is_some();
            let tip = if playing {
                "Stop (Ctrl+P)"
            } else {
                "Play (Ctrl+P)"
            };
            if widgets::tool_button(ui, "play", tip, playing, true).clicked() {
                if playing {
                    self.stop();
                } else {
                    self.play();
                }
            }
            let paused = self.playing.as_ref().is_some_and(|p| p.paused);
            if widgets::tool_button(ui, "pause", "Pause (Ctrl+Shift+P)", paused, false).clicked() {
                self.toggle_pause();
            }
            if widgets::tool_button(ui, "step-forward", "Step one frame", false, false).clicked() {
                self.step();
            }
        });
        // A newer release, at the right end.
        let right = egui::Rect::from_min_max(egui::pos2(center.max.x, full.min.y), full.max);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right.shrink2(vec2(10.0, 0.0)))
                .layout(Layout::right_to_left(Align::Center)),
        );
        self.update_pill(&mut child);
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        ui.horizontal_centered(|ui| {
            ui.add_space(10.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            if let Some(last) = self.console.last() {
                icons::inline(ui, last.level.icon(), 12.0, last.level.color(&t));
                let text = last.text.lines().next().unwrap_or_default().to_owned();
                let color = if last.level == Level::Info {
                    t.text_dim
                } else {
                    last.level.color(&t)
                };
                if ui
                    .add(
                        egui::Label::new(RichText::new(text).size(11.5).color(color))
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                    .clicked()
                {
                    self.bottom = Bottom::Console;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing.x = 18.0;
                let small = |s: String| RichText::new(s).size(11.5).color(t.text_dim);
                ui.label(small(self.gpu_name.clone()));
                if let Some((done, total)) = self.cache.import_progress() {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui
                        .add(
                            egui::Label::new(RichText::new("Cancel").size(11.5).color(t.accent))
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text("Stop importing what hasn't started (Assets > Refresh after a change imports it)")
                        .clicked()
                    {
                        self.cache.cancel_imports();
                    }
                    ui.label(small(format!("Importing assets {done}/{total}")));
                    ui.add(egui::Spinner::new().size(11.0));
                    ui.spacing_mut().item_spacing.x = 18.0;
                }
                ui.label(small(format!("{} entities", self.scene.world().len())));
                if self.selection.len() > 1 {
                    ui.label(small(format!("{} selected", self.selection.len())));
                }
                if let Some(p) = &self.playing {
                    let scripts = p.runtime.as_ref().map_or(0, Runtime::instance_count);
                    let state = if p.paused { "Paused" } else { "Playing" };
                    ui.label(
                        RichText::new(format!("{state} · {scripts} scripts"))
                            .size(11.5)
                            .color(t.accent),
                    );
                }
            });
        });
    }

    fn inspector_panel(&mut self, ui: &mut Ui) {
        let _s = umbara_assets::profile::scope("Editor: Inspector");
        let locked = self.inspector_lock.is_some();
        let mut toggle = false;
        let mut close = false;
        // The Inspector, and the tabs Window opened beside it.
        let mut shown = vec![(RightTab::Inspector, "sliders-horizontal", "Inspector")];
        if self.lighting_tab {
            shown.push((RightTab::Lighting, "sun", "Lighting"));
        }
        if self.occlusion_tab {
            shown.push((RightTab::Occlusion, "eye-off", "Occlusion Culling"));
        }
        if self.navigation_tab {
            shown.push((RightTab::Navigation, "route", "Navigation"));
        }
        let active = match shown.iter().position(|(tab, ..)| *tab == self.right_tab) {
            Some(i) => i,
            None => {
                self.right_tab = RightTab::Inspector;
                0
            }
        };
        let tabs: Vec<(&str, &str)> = shown.iter().map(|&(_, icon, name)| (icon, name)).collect();
        let right_tab = self.right_tab;
        let clicked = widgets::panel_tabs(ui, &tabs, active, |ui| match right_tab {
            RightTab::Inspector => {
                let (icon, tip) = if locked {
                    ("lock", "Unlock the Inspector")
                } else {
                    ("lock-open", "Lock the Inspector on what it shows")
                };
                toggle = icons::small_button(ui, icon, tip).clicked();
            }
            RightTab::Lighting => {
                close = icons::small_button(ui, "x", "Close the Lighting tab").clicked();
            }
            RightTab::Occlusion => {
                close = icons::small_button(ui, "x", "Close the Occlusion Culling tab").clicked();
            }
            RightTab::Navigation => {
                close = icons::small_button(ui, "x", "Close the Navigation tab").clicked();
            }
        });
        if let Some(&(tab, ..)) = clicked.and_then(|i| shown.get(i)) {
            self.right_tab = tab;
        }
        if close {
            match self.right_tab {
                RightTab::Lighting => self.lighting_tab = false,
                RightTab::Occlusion => {
                    self.occlusion_tab = false;
                }
                RightTab::Navigation => {
                    self.navigation_tab = false;
                }
                RightTab::Inspector => {}
            }
            self.right_tab = RightTab::Inspector;
        }
        match self.right_tab {
            RightTab::Lighting => {
                self.lighting_panel(ui);
                return;
            }
            RightTab::Occlusion => {
                self.occlusion_panel(ui);
                return;
            }
            RightTab::Navigation => {
                self.navigation_panel(ui);
                return;
            }
            RightTab::Inspector => {}
        }
        if toggle {
            self.inspector_lock = if locked {
                None
            } else {
                Some(self.selection.clone())
            };
        }
        if let Some(l) = &mut self.inspector_lock {
            l.retain_alive(&self.scene);
        }
        let shown = self
            .inspector_lock
            .clone()
            .unwrap_or_else(|| self.selection.clone());
        let tags = self.tags_and_layers();
        let graphics = self.graphics_settings();
        let light_layers = self.light_layer_names();
        let mut ictx = inspector::Context {
            db: &self.db,
            cache: &mut self.cache,
            scripts: &mut self.script_fields,
            clipboard: &mut self.component_clipboard,
            tags: &tags,
            light_layers: light_layers.clone(),
            entities: Default::default(),
            gpu: self.gpu.as_mut().map(|g| (g, graphics)),
            pending: None,
            file_edits: Vec::new(),
            mixed: Vec::new(),
            prefix: String::new(),
            events: Default::default(),
            view_camera: Some(crate::lod_bar::ViewCamera::of(&self.scene_view.camera)),
            euler_edits: Vec::new(),
        };
        if !shown.is_empty() {
            self.inspected_asset = None;
        }
        if let Some(path) = self.inspected_asset.clone().filter(|_| shown.is_empty()) {
            // The settings above, the preview below.
            let full = ui.available_rect_before_wrap();
            let previewed = crate::preview::previewable(AssetKind::of(&path))
                .then(|| self.db.guid(&path).map(str::to_owned))
                .flatten();
            let height = match &previewed {
                Some(_) if self.preview.folded => 26.0,
                // Nothing to set: the preview takes the room.
                Some(_) if !crate::asset_inspector::has_settings(&path) => {
                    (full.height() - 44.0).max(crate::preview::HEIGHT.min(full.height()))
                }
                Some(_) => crate::preview::HEIGHT.min(full.height() * 0.6),
                None => 0.0,
            };
            let split = full.bottom() - height;
            let top = egui::Rect::from_min_max(full.min, egui::pos2(full.right(), split));
            let action = ui
                .scope_builder(egui::UiBuilder::new().max_rect(top), |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            inspector::set_value_column(ui, Some(ui.max_rect()));
                            crate::asset_inspector::ui(ui, &path, &mut ictx)
                        })
                        .inner
                })
                .inner;
            // Assets it wrote (a material's colour, a clip's keys): undoable.
            let edits = std::mem::take(&mut ictx.file_edits);
            let pending = ictx.pending.take();
            for (path, before) in edits {
                self.history.touch_file_bytes(&path, before);
            }
            match action {
                Some(crate::asset_inspector::AssetAction::TextureImport(guid, s)) => {
                    self.touch_meta(&guid);
                    match self.db.set_texture_import(&guid, s) {
                        Ok(()) => self.cache.invalidate(&[guid]),
                        Err(e) => self.console.error(e),
                    }
                }
                Some(crate::asset_inspector::AssetAction::CopyShader(material, key)) => {
                    self.copy_builtin_shader(&material, &key);
                }
                Some(crate::asset_inspector::AssetAction::SpriteClip(guid, fps)) => {
                    self.sprite_clip(&guid, fps);
                }
                Some(crate::asset_inspector::AssetAction::AudioImport(guid, s)) => {
                    self.touch_meta(&guid);
                    match self.db.set_audio_import(&guid, s) {
                        Ok(()) => self.cache.invalidate(&[guid]),
                        Err(e) => self.console.error(e),
                    }
                }
                Some(crate::asset_inspector::AssetAction::ModelImport(guid, s)) => {
                    self.touch_meta(&guid);
                    match self.db.set_model_import(&guid, s) {
                        Ok(()) => {
                            self.cache.invalidate(std::slice::from_ref(&guid));
                            // Its placed instances, as it imports now.
                            if self.playing.is_none() {
                                self.sync_instances(&[guid], true);
                            }
                        }
                        Err(e) => self.console.error(e),
                    }
                }
                Some(crate::asset_inspector::AssetAction::Inspector(a)) => self.inspector_action(a),
                None => {}
            }
            if let Some(a) = pending {
                self.inspector_action(a);
            }
            if let Some(guid) = previewed {
                let bottom = egui::Rect::from_min_max(egui::pos2(full.left(), split), full.max);
                let prefab = (AssetKind::of(&path) == AssetKind::Prefab)
                    .then(|| self.load_prefab(&guid))
                    .flatten();
                let graphics = self.graphics_settings();
                let mut assets = Assets {
                    db: &self.db,
                    cache: &mut self.cache,
                    graphics: &graphics,
                };
                let preview = &mut self.preview;
                let gpu = self.gpu.as_mut();
                ui.scope_builder(egui::UiBuilder::new().max_rect(bottom), |ui| {
                    preview.ui(ui, &path, &guid, &mut assets, gpu, prefab.as_deref());
                });
            }
            inspector::set_value_column(ui, None);
            return;
        }
        self.preview.stop();
        let action = inspector::ui(ui, &mut self.scene, &shown, &mut ictx);
        inspector::set_value_column(ui, None);
        let pending = ictx.pending.take();
        for (path, before) in std::mem::take(&mut ictx.file_edits) {
            self.history.touch_file_bytes(&path, before);
        }
        if let Some(action) = action.or(pending) {
            self.inspector_action(action);
        }
    }

    fn hierarchy_panel(&mut self, ui: &mut Ui) {
        let _s = umbara_assets::profile::scope("Editor: Hierarchy");
        // Prefab mode: what is being edited, and the way back.
        if let Some(back) = self.prefab_return.clone() {
            let t = Tokens::get(ui.ctx());
            let mut go_back = false;
            egui::Frame::new()
                .fill(inspector::PREFAB_BLUE.gamma_multiply(0.25))
                .inner_margin(egui::Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        go_back =
                            icons::small_button(ui, "arrow-left", "Back to the scene").clicked();
                        icons::inline(ui, "package", 14.0, inspector::PREFAB_BLUE);
                        ui.label(
                            RichText::new(format!("Editing {}", self.scene.name)).color(t.text),
                        );
                    });
                });
            if go_back {
                self.guard(Pending::OpenScene(back));
            }
        }
        let mut create = None;
        widgets::panel_tabs(ui, &[("list-tree", "Hierarchy")], 0, |ui| {
            let resp = icons::small_button(ui, "plus", "Create");
            egui::Popup::menu(&resp)
                .style(theme::menu_style)
                .show(|ui| hierarchy::create_menu(ui, &mut create));
        });
        if let Some(c) = create {
            self.create(c, None);
        }
        self.hierarchy.keys =
            self.focus == Area::Hierarchy && !ui.ctx().egui_wants_keyboard_input();
        let action = self.hierarchy.ui(
            ui,
            &mut self.scene,
            &mut self.selection,
            &mut self.vis,
            &mut self.history,
        );
        let editing = self.playing.is_none();
        match action {
            Some(hierarchy::Action::Frame(e)) => self.frame(e),
            Some(hierarchy::Action::Create { what, parent }) => self.create(what, parent),
            Some(hierarchy::Action::Delete) if editing => self.delete_selected(),
            Some(hierarchy::Action::Duplicate) if editing => self.duplicate_selected(),
            Some(hierarchy::Action::Copy) => self.copy_selected(ui.ctx()),
            Some(hierarchy::Action::Cut) if editing => self.cut_selected(ui.ctx()),
            Some(hierarchy::Action::Paste { as_child }) if editing => self.paste(as_child),
            Some(hierarchy::Action::CreatePrefab(e)) if editing => {
                let dir = self.browser_dir();
                let id = self.scene.id(e);
                self.create_prefabs(&dir, &[id]);
            }
            Some(hierarchy::Action::OpenPrefab(e)) => {
                let guid = self
                    .scene
                    .get::<umbara_scene::components::PrefabLink>(e)
                    .map(|l| l.prefab.0);
                if let Some(path) = guid.and_then(|g| self.prefab_path(&g)) {
                    self.guard(Pending::OpenPrefab(path));
                }
            }
            Some(hierarchy::Action::SelectPrefab(e)) => {
                if let Some(l) = self.scene.get::<umbara_scene::components::PrefabLink>(e) {
                    self.ping(&l.prefab.0);
                }
            }
            Some(hierarchy::Action::Unpack(e)) if editing => self.on_prefab(e, "unpack"),
            Some(hierarchy::Action::DropAsset { asset, on }) => {
                let at = on.map_or(self.scene_view.camera.pivot, |e| {
                    self.scene.global_matrix(e).transform_point3(Vec3::ZERO)
                });
                self.drop_asset(&asset, at, Vec3::Y, on, on);
            }
            _ => {}
        }
    }

    fn center_panel(&mut self, ui: &mut Ui) {
        let animator = self
            .animator_graph
            .open
            .then(|| self.animator_graph.title());
        if animator.is_none() && self.center == Center::Animator {
            self.center = Center::Scene;
        }
        if !self.packages_tab && self.center == Center::Packages {
            self.center = Center::Scene;
        }
        let mut shown = vec![
            (Center::Scene, "grid-3x3", "Scene"),
            (Center::Game, "gamepad-2", "Game"),
        ];
        if let Some(name) = &animator {
            shown.push((Center::Animator, "list-tree", name.as_str()));
        }
        if self.packages_tab {
            shown.push((Center::Packages, "package", "PKG Manager"));
        }
        let active = shown
            .iter()
            .position(|(c, ..)| *c == self.center)
            .unwrap_or(0);
        let tabs: Vec<(&str, &str)> = shown.iter().map(|&(_, i, n)| (i, n)).collect();
        let center = self.center;
        let mut close = false;
        let clicked = widgets::panel_tabs(ui, &tabs, active, |ui| match center {
            Center::Animator => {
                close = icons::small_button(ui, "x", "Close the Animator tab").clicked();
            }
            Center::Packages => {
                close = icons::small_button(ui, "x", "Close the PKG Manager tab").clicked();
            }
            Center::Scene | Center::Game => {}
        });
        if let Some(&(c, ..)) = clicked.and_then(|i| shown.get(i)) {
            self.center = c;
        }
        if close {
            match self.center {
                Center::Animator => self.animator_graph.open = false,
                Center::Packages => self.packages_tab = false,
                _ => {}
            }
            self.center = Center::Scene;
        }
        if self.center == Center::Animator {
            self.animator_graph_ui(ui);
            return;
        }
        if self.center == Center::Packages {
            self.pkg_manager_ui(ui);
            return;
        }
        self.view_toolbar(ui);
        let graphics = match &self.playing {
            Some(p) => p.graphics.clone(),
            None => self.graphics_settings(),
        };
        // The lines the game's scripts drew, for the Scene view (with its gizmos) and the
        // Game view (with its Gizmos button).
        let lines = if self.center == Center::Scene || self.game_gizmos {
            self.debug_lines()
        } else {
            Vec::new()
        };
        ui.ctx().data_mut(|d| {
            d.insert_temp(viewport::debug_lines_id(), std::sync::Arc::new(lines));
        });
        self.scene_view.navmesh = if self.navigation_tab && self.navigation.show {
            self.scene_navmesh()
        } else {
            None
        };
        self.scene_view.nav_paths = match self.playing.as_ref().and_then(|p| p.runtime.as_ref()) {
            Some(rt) if self.navigation_tab && self.navigation.show => rt.navigation().paths(),
            _ => Vec::new(),
        };
        let mut assets = Assets {
            db: &self.db,
            cache: &mut self.cache,
            graphics: &graphics,
        };
        match self.center {
            // Their own pages, drawn instead (see `center_panel`).
            Center::Animator | Center::Packages => {}
            Center::Scene => {
                let action = self.scene_view.ui(
                    ui,
                    &mut self.scene,
                    &mut self.selection,
                    self.tool,
                    &self.vis,
                    &mut assets,
                    self.gpu.as_mut(),
                );
                match action {
                    Some(ViewAction::Frame) => self.frame_selected(),
                    Some(ViewAction::Drop { asset, at, up, on }) => {
                        self.drop_asset(&asset, at, up, on, None);
                    }
                    None => {}
                }
            }
            Center::Game => {
                if let Some(st) = &mut self.game_stats {
                    // Frames a second only mean something while the game runs (the editor
                    // otherwise draws when something changes): the real time between frames,
                    // averaged.
                    st.fps = match &self.playing {
                        Some(p) if !p.paused => {
                            let dt = ui.ctx().input(|i| i.unstable_dt).clamp(1e-4, 1.0);
                            let now = 1.0 / dt;
                            Some(st.fps.map_or(now, |f| f + (now - f) * 0.05))
                        }
                        _ => None,
                    };
                    st.physics = self
                        .playing
                        .as_ref()
                        .and_then(|p| p.runtime.as_ref())
                        .map(Runtime::physics_stats);
                    st.frame_generation = match self.playing.as_ref().and_then(|p| p.fg.now) {
                        Some(viewport::GameFrame::Draw { multiplier }) => multiplier,
                        Some(_) => st.frame_generation,
                        None => 1,
                    };
                }
                let ui_state = self
                    .playing
                    .as_ref()
                    .map(|p| p.ui.clone())
                    .unwrap_or_default();
                // Frame generation, while playing: a frame drawn and those between made, or one
                // made shown.
                let frame = self
                    .playing
                    .as_ref()
                    .and_then(|p| p.fg.now)
                    .unwrap_or(viewport::GameFrame::Draw { multiplier: 1 });
                let shown = viewport::game_ui(
                    ui,
                    &self.scene,
                    &mut assets,
                    self.gpu.as_mut(),
                    self.game_aspect,
                    self.game_stats.as_mut(),
                    &ui_state,
                    self.playing.is_some(),
                    frame,
                );
                if let Some(p) = &mut self.playing
                    && let viewport::GameFrame::Draw { multiplier } = frame
                {
                    // The frames made shown next (the first was shown now), then the one
                    // drawn.
                    p.fg.next.clear();
                    if shown.generated > 0 {
                        p.fg.next
                            .extend((1..shown.generated).map(viewport::GameFrame::Generated));
                        p.fg.next.push_back(viewport::GameFrame::Drawn);
                    }
                    p.fg.gpu_ms = shown.gpu_ms.or(p.fg.gpu_ms);
                    p.fg.period = p.fg.gpu_ms.map(|ms| {
                        Duration::from_secs_f32(ms.max(0.0) / 1000.0 / multiplier.max(1) as f32)
                    });
                }
                let (rect, pressed, px) = (shown.rect, shown.pressed, shown.size);
                self.game_rect = Some(rect);
                self.game_px = px;
                if std::mem::take(&mut self.shot_requested) {
                    let max = self.gpu.as_ref().map_or(8192, Gpu::max_size);
                    let size = umbara_runtime::capture::scaled(px, self.shot_scale, max);
                    let img = self
                        .gpu
                        .as_mut()
                        .and_then(|g| g.capture(&self.scene, &mut assets, size));
                    self.save_screenshot(img);
                }
                if pressed && self.playing.is_some() {
                    self.game_focus = true;
                }
            }
        }
    }

    /// The bar along the top of the Scene view (the transform tools, framing) or of the Game
    /// view (its aspect).
    fn view_toolbar(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), 36.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 0.0, t.panel);
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(1.0, t.separator),
        );
        let inner = rect.shrink2(vec2(8.0, 0.0));
        let mut left = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let mut right = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::right_to_left(Align::Center)),
        );
        match self.center {
            // Their own pages, drawn instead (see `center_panel`).
            Center::Animator | Center::Packages => {}
            Center::Scene => {
                widgets::tool_group(&mut left, |ui| {
                    for tool in Tool::ALL {
                        let keys = crate::shortcuts::label(ui.ctx(), tool.command());
                        let tip = if keys.is_empty() {
                            tool.tooltip().to_owned()
                        } else {
                            format!("{} ({keys})", tool.tooltip())
                        };
                        if widgets::tool_button(ui, tool.icon(), &tip, self.tool == tool, false)
                            .clicked()
                        {
                            self.tool = tool;
                        }
                    }
                });
                left.add_space(6.0);
                let o = &mut self.scene_view.options;
                widgets::tool_group(&mut left, |ui| {
                    let (label, tip) = match o.pivot {
                        PivotMode::Pivot => ("Pivot", "The gizmo on the active entity (Z)"),
                        PivotMode::Center => ("Center", "The gizmo in the selection's middle (Z)"),
                    };
                    if widgets::text_button(ui, label, tip, false).clicked() {
                        o.pivot = match o.pivot {
                            PivotMode::Pivot => PivotMode::Center,
                            PivotMode::Center => PivotMode::Pivot,
                        };
                    }
                    let (label, tip) = match o.space {
                        Space::Global => ("Global", "The world's axes (X)"),
                        Space::Local => ("Local", "The active entity's axes (X)"),
                    };
                    if widgets::text_button(ui, label, tip, false).clicked() {
                        o.space = match o.space {
                            Space::Global => Space::Local,
                            Space::Local => Space::Global,
                        };
                    }
                });
                left.add_space(6.0);
                let snap = widgets::tool_group(&mut left, |ui| {
                    widgets::tool_button(
                        ui,
                        "magnet",
                        "Snapping increments (hold Ctrl while dragging; V snaps to vertices)",
                        false,
                        false,
                    )
                });
                egui::Popup::menu(&snap).show(|ui| {
                    ui.set_min_width(220.0);
                    ui.label(RichText::new("Snap increments (Ctrl)").strong());
                    egui::Grid::new("snap-grid").num_columns(2).show(ui, |ui| {
                        ui.label("Move");
                        crate::number::number(
                            ui,
                            &mut o.snap_move,
                            crate::number::NumberOpts {
                                speed: 0.01,
                                range: Some((0.001, 100.0)),
                                width: Some(80.0),
                                ..Default::default()
                            },
                        );
                        ui.end_row();
                        ui.label("Rotate");
                        crate::number::number(
                            ui,
                            &mut o.snap_rotate,
                            crate::number::NumberOpts {
                                speed: 0.5,
                                range: Some((0.1, 180.0)),
                                suffix: "°",
                                width: Some(80.0),
                                ..Default::default()
                            },
                        );
                        ui.end_row();
                        ui.label("Scale");
                        crate::number::number(
                            ui,
                            &mut o.snap_scale,
                            crate::number::NumberOpts {
                                speed: 0.01,
                                range: Some((0.001, 10.0)),
                                width: Some(80.0),
                                ..Default::default()
                            },
                        );
                        ui.end_row();
                    });
                });

                left.add_space(6.0);
                let gizmos = widgets::tool_group(&mut left, |ui| {
                    widgets::tool_button(ui, "box", "Gizmos", o.gizmos.show, false)
                });
                widgets::dropdown(&gizmos)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_min_width(260.0);
                        let g = &mut o.gizmos;
                        widgets::dropdown_check(ui, &mut g.show, "Show Gizmos");
                        ui.separator();
                        ui.add_enabled_ui(g.show, |ui| {
                            widgets::dropdown_check(ui, &mut g.icons, "Camera and Light Icons");
                            widgets::dropdown_check(ui, &mut g.camera_frustums, "Camera Frustums");
                            widgets::dropdown_check(
                                ui,
                                &mut g.light_ranges,
                                "Light and Sound Ranges (selected)",
                            );
                            widgets::dropdown_check(
                                ui,
                                &mut g.reflection_probes,
                                "Reflection Probe Boxes",
                            );
                            widgets::dropdown_check(
                                ui,
                                &mut g.volumes,
                                "Volume and Reverb Zone Shapes",
                            );
                            widgets::dropdown_check(
                                ui,
                                &mut g.all_colliders,
                                "All Colliders (physics debug)",
                            );
                        });
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            ui.label("Handle Size");
                            widgets::slider(ui, &mut g.handle_size, 0.5..=3.0, 2).on_hover_text(
                                "The move, rotate and scale handles' size on screen",
                            );
                        });
                        ui.separator();
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(16, 4))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("The selection's colliders are always drawn.")
                                        .size(11.0)
                                        .color(Tokens::get(ui.ctx()).text_faint),
                                );
                            });
                    });

                let mut frame = false;
                let some = !self.selection.is_empty();
                right.add_enabled_ui(some, |ui| {
                    if widgets::tool_button(ui, "scan", "Frame selected (F)", false, false)
                        .clicked()
                    {
                        frame = true;
                    }
                });
                right.add_space(4.0);
                let cam = widgets::tool_button(&mut right, "video", "Scene camera", false, false);
                egui::Popup::menu(&cam).show(|ui| {
                    ui.set_min_width(240.0);
                    ui.label(RichText::new("Scene Camera").strong());
                    egui::Grid::new("camera-grid")
                        .num_columns(2)
                        .show(ui, |ui| {
                            let c = &mut self.scene_view;
                            ui.label("Field of View");
                            widgets::slider_with(
                                ui,
                                &mut c.camera.fov,
                                4.0..=120.0,
                                widgets::SliderOpts {
                                    decimals: 0,
                                    width: Some(170.0),
                                    ..Default::default()
                                },
                            );
                            ui.end_row();
                            ui.label("Speed");
                            widgets::slider_with(
                                ui,
                                &mut c.options.camera_speed,
                                0.01..=10.0,
                                widgets::SliderOpts {
                                    width: Some(170.0),
                                    logarithmic: true,
                                    ..Default::default()
                                },
                            );
                            ui.end_row();
                            ui.label("Isometric");
                            ui.checkbox(&mut c.camera.orthographic, "");
                            ui.end_row();
                        });
                    ui.label(
                        RichText::new("While flying, the wheel changes the speed")
                            .size(11.0)
                            .color(t.text_faint),
                    );
                });
                right.add_space(4.0);
                // What the view shows: lit, or one part of it (highlighted while it's not lit).
                let debug = self.scene_view.debug_view;
                let other = debug != umbara_render::DebugView::Lit;
                let shading = widgets::tool_button(
                    &mut right,
                    "globe",
                    &format!("Shading: {}", debug.label()),
                    other,
                    other,
                );
                widgets::dropdown(&shading).show(|ui| {
                    ui.set_min_width(170.0);
                    for d in umbara_render::DebugView::ALL {
                        let on = self.scene_view.debug_view == d;
                        if widgets::dropdown_item(ui, on, d.label()).clicked() {
                            self.scene_view.debug_view = d;
                        }
                    }
                });
                // Path traced: more paths each frame until it's settled.
                if self.scene_view.debug_view == umbara_render::DebugView::PathTraced {
                    right.ctx().request_repaint();
                }
                right.add_space(4.0);
                let two_d = self.scene_view.camera.two_d;
                if widgets::text_button(&mut right, "2D", "2D mode (2)", two_d).clicked() {
                    self.scene_view.toggle_2d();
                }
                if frame {
                    self.frame_selected();
                }
            }
            Center::Game => {
                // While playing it also says (and changes) how the view is now: unticked,
                // the panels come back without stopping.
                let playing = self.playing.is_some();
                let on = if playing {
                    self.maximized == Some(Area::Center)
                } else {
                    self.maximize_on_play
                };
                if widgets::text_button(
                    &mut right,
                    "Maximize On Play",
                    if playing {
                        "Show the Game view alone while playing (now too: click to bring the panels back)"
                    } else {
                        "Show the Game view alone while playing"
                    },
                    on,
                )
                .clicked()
                {
                    self.maximize_on_play = !on;
                    if playing {
                        self.maximized = (!on).then_some(Area::Center);
                        // Put back by hand: Stop has nothing left to undo.
                        self.unmaximize_on_stop = !on;
                    }
                }
                // The game's sound, for the editor only (the game sets its own on top).
                let muted = self.game_volume <= 0.0;
                let icon = if muted { "volume-x" } else { "volume-2" };
                let sound = widgets::tool_button(&mut left, icon, "Volume", false, false);
                egui::Popup::menu(&sound).show(|ui| {
                    ui.label(RichText::new("Volume").strong());
                    ui.add_space(2.0);
                    widgets::slider_with(
                        ui,
                        &mut self.game_volume,
                        0.0..=1.0,
                        widgets::SliderOpts {
                            width: Some(200.0),
                            ..Default::default()
                        },
                    );
                });
                left.add_space(2.0);
                let shot = widgets::tool_button(&mut left, "camera", "Screenshot", false, false);
                let max = self.gpu.as_ref().map_or(8192, Gpu::max_size);
                egui::Popup::menu(&shot).show(|ui| {
                    ui.set_min_width(200.0);
                    ui.label(RichText::new("Screenshot").strong());
                    ui.add_space(2.0);
                    widgets::tool_group(ui, |ui| {
                        for s in viewport::SHOT_SCALES {
                            let on = self.shot_scale == s;
                            let tip = format!("{s} times the Game view's resolution");
                            if widgets::text_button(ui, &format!("{s}×"), &tip, on).clicked() {
                                self.shot_scale = s;
                            }
                        }
                    });
                    let [w, h] =
                        umbara_runtime::capture::scaled(self.game_px, self.shot_scale, max);
                    ui.weak(format!("{w} × {h} pixels"));
                    ui.add_space(4.0);
                    if ui.button("Save…").clicked() {
                        self.shot_requested = true;
                    }
                });
                let gizmos = self.game_gizmos;
                if widgets::text_button(
                    &mut right,
                    "Gizmos",
                    "Show the lines scripts draw (Debug)",
                    gizmos,
                )
                .clicked()
                {
                    self.game_gizmos = !gizmos;
                }
                let stats = self.game_stats.is_some();
                if widgets::text_button(&mut right, "Stats", "Frame rate, draw calls…", stats)
                    .clicked()
                {
                    self.game_stats = (!stats).then(GameStats::default);
                }
                right.add_space(10.0);
                widgets::combo("game-aspect")
                    .selected_text(self.game_aspect.label())
                    .width(140.0)
                    .show_ui(&mut right, |ui| {
                        for a in GameAspect::PRESETS {
                            ui.selectable_value(&mut self.game_aspect, a, a.label());
                        }
                    });
            }
        }
    }

    fn bottom_panel(&mut self, ui: &mut Ui) {
        let _s = umbara_assets::profile::scope("Editor: Bottom Panel");
        // Project and Console, and the tabs Window opened beside them.
        let mut shown = vec![
            (Bottom::Project, "folder", "Project"),
            (Bottom::Console, "square-terminal", "Console"),
        ];
        if self.profiler_tab {
            shown.push((Bottom::Profiler, "activity", "Profiler"));
        }
        if self.animation_tab {
            shown.push((Bottom::Animation, "clapperboard", "Animation"));
        }
        let active = match shown.iter().position(|(tab, ..)| *tab == self.bottom) {
            Some(i) => i,
            None => {
                self.bottom = Bottom::Project;
                0
            }
        };
        let tabs: Vec<(&str, &str)> = shown.iter().map(|&(_, icon, name)| (icon, name)).collect();
        let (console, profiler) = (&mut self.console, &mut self.profiler);
        let bottom = self.bottom;
        let mut close = false;
        let clicked = widgets::panel_tabs(ui, &tabs, active, |ui| match bottom {
            Bottom::Console => console.toolbar(ui),
            Bottom::Profiler => {
                close = icons::small_button(ui, "x", "Close the Profiler tab").clicked();
                profiler.toolbar(ui);
            }
            Bottom::Animation => {
                close = icons::small_button(ui, "x", "Close the Animation tab").clicked();
            }
            Bottom::Project => {}
        });
        if let Some(&(tab, ..)) = clicked.and_then(|i| shown.get(i)) {
            self.bottom = tab;
        }
        if close {
            match self.bottom {
                Bottom::Profiler => self.profiler_tab = false,
                Bottom::Animation => self.animation_tab = false,
                _ => {}
            }
            self.bottom = Bottom::Project;
        }
        match self.bottom {
            Bottom::Profiler => self.profiler.ui(ui),
            Bottom::Animation => {
                if self.playing.is_some() {
                    ui.add_space(16.0);
                    ui.vertical_centered(|ui| {
                        ui.label("Animations play with the game: stop it to edit them.");
                    });
                    return;
                }
                let tags = self.tags_and_layers();
                let selected = self.selection.as_slice().first().copied();
                let dt = ui.ctx().input(|i| i.stable_dt);
                let light_layers = self.light_layer_names();
                let mut ictx = inspector::Context {
                    db: &self.db,
                    cache: &mut self.cache,
                    scripts: &mut self.script_fields,
                    clipboard: &mut self.component_clipboard,
                    tags: &tags,
                    light_layers: light_layers.clone(),
                    entities: Default::default(),
                    gpu: None,
                    pending: None,
                    file_edits: Vec::new(),
                    mixed: Vec::new(),
                    prefix: String::new(),
                    events: Default::default(),
                    view_camera: None,
                    euler_edits: Vec::new(),
                };
                let action = self
                    .timeline
                    .ui(ui, &mut self.scene, selected, &mut ictx, dt);
                for (path, before) in std::mem::take(&mut ictx.file_edits) {
                    self.history.touch_file_bytes(&path, before);
                }
                match action {
                    Some(crate::timeline::TimelineAction::EndPreview(before)) => {
                        let selected = self.selected_ids();
                        let scene = Scene::from_data(self.scene.name.clone(), &before);
                        self.replace_scene(scene, &selected);
                    }
                    Some(crate::timeline::TimelineAction::Error(e)) => self.console.error(e),
                    Some(crate::timeline::TimelineAction::Created) => self.refresh_assets(),
                    Some(crate::timeline::TimelineAction::StartPreview) | None => {}
                }
            }
            Bottom::Console => {
                if let Some((file, line)) = self.console.ui(ui) {
                    let path = self.db.root().join(&file);
                    self.open_script(&path, Some(line));
                }
            }
            Bottom::Project => {
                let Some(project) = &self.project else {
                    return;
                };
                let assets = project.assets();
                let focused = self.focus == Area::Bottom;
                self.browser.wanted.clear();
                let action = self.browser.ui(ui, &assets, self.hierarchy_w, focused);
                self.update_thumbnails(ui.ctx());
                // A newly selected asset the Inspector shows takes it, as does a click on
                // the selected one (after the Inspector went to something else).
                let picked = self.browser.selected().map(Path::to_owned);
                let clicked = self.browser.take_clicked();
                if picked != self.browser.inspected || clicked {
                    self.browser.inspected.clone_from(&picked);
                    if let Some(p) = picked.filter(|p| crate::asset_inspector::inspects(p)) {
                        self.inspected_asset = Some(p);
                        self.selection.set(None);
                        self.inspector_lock = None;
                    }
                }
                match action {
                    Some(project_browser::Action::Info(s)) => {
                        self.console.info(s);
                        self.refresh_assets();
                    }
                    Some(project_browser::Action::Error(s)) => self.console.error(s),
                    Some(project_browser::Action::OpenScene(path)) => {
                        self.guard(Pending::OpenScene(path));
                    }
                    Some(project_browser::Action::Instantiate(path)) => {
                        let at = self.scene_view.camera.pivot;
                        self.instantiate_model(&path, at, None);
                    }
                    Some(project_browser::Action::OpenPrefab(path)) => {
                        self.guard(Pending::OpenPrefab(path));
                    }
                    Some(project_browser::Action::OpenInputActions(path)) => {
                        if let Err(e) = self.input_editor.open(&path) {
                            self.console.error(e);
                        }
                    }
                    Some(project_browser::Action::OpenShaderGraph(path)) => {
                        self.open_shader_graph(&path);
                    }
                    Some(project_browser::Action::Converted(path, message)) => {
                        self.console.info(message);
                        self.refresh_assets();
                        self.open_script(&path, None);
                    }
                    Some(project_browser::Action::OpenAnimator(path)) => {
                        self.open_animator(&path);
                    }
                    Some(project_browser::Action::CreatePrefabs { dir, ids }) => {
                        self.create_prefabs(&dir, &ids);
                    }
                    Some(project_browser::Action::Changed) => self.refresh_assets(),
                    Some(project_browser::Action::Moved { from, to }) => {
                        self.refresh_assets();
                        self.follow_move(&from, &to);
                    }
                    Some(project_browser::Action::CreateVariant(path)) => {
                        self.create_variant(&path);
                    }
                    Some(project_browser::Action::CreateImpostor(path)) => {
                        if let Some(guid) = self.db.guid(&path).map(str::to_owned) {
                            self.impostor_window.open_on(&guid);
                        }
                    }
                    Some(project_browser::Action::OpenScript(path)) => {
                        self.open_script(&path, None);
                    }
                    Some(project_browser::Action::FindReferences(path)) => {
                        self.references = Some(self.find_references(&path, false));
                    }
                    Some(project_browser::Action::Delete(path)) => self.request_delete(&path),
                    Some(project_browser::Action::ExportPackage(paths)) => {
                        self.export_package(&paths);
                    }
                    Some(project_browser::Action::ImportPackage) => self.import_package(),
                    Some(project_browser::Action::OpenPackage(file)) => {
                        if let Some(root) = self.project.as_ref().map(|p| p.root.clone()) {
                            self.open_package(&file, &root);
                        }
                    }
                    None => {}
                }
            }
        }
    }

    /// The start page, until a project is open.
    fn home(&mut self, ui: &mut Ui) {
        let recent = self.recent.clone();
        let notice = self.pending_package.as_ref().map(|p| {
            format!(
                "Open or create a project to import {} into",
                p.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            )
        });
        match home::ui(
            ui,
            &recent,
            &self.gpu_name,
            self.home_error.as_deref(),
            notice.as_deref(),
        ) {
            Some(home::Action::Open(path)) => self.start_opening_project(&path),
            Some(home::Action::Forget(i)) => {
                if i < self.recent.len() {
                    self.recent.remove(i);
                }
            }
            Some(home::Action::PickExisting) => self.pick_project(),
            Some(home::Action::Create) => self.start_new_project(),
            None => {}
        }
    }

    /// Assets > Set Up Git Merging (see [`crate::vcs::set_up_git`]).
    fn set_up_git_merging(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        let exe = std::env::current_exe().unwrap_or_else(|_| "umbara".into());
        match crate::vcs::set_up_git(&project.root, &exe) {
            Ok(done) => self.console.info(done),
            Err(e) => self.console.error(e),
        }
        self.bottom = Bottom::Console;
    }

    /// Assets > Open Script Project: the API's types where luau-lsp finds them, VS Code set up
    /// to use them, and the project opened in it (or its folder, without VS Code).
    fn open_script_project(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        let root = project.root.clone();
        match write_script_project(&root) {
            Ok(written) => {
                if written {
                    self.console.info(
                        "Wrote Library/Types/umbara.d.luau and .vscode/settings.json for luau-lsp",
                    );
                }
                if open_in_vscode(&root).is_err() {
                    self.console.warn(
                        "VS Code wasn't found: open the project folder in an editor with luau-lsp",
                    );
                    let _ = open::that_detached(&root);
                } else if !debug_extension_installed() {
                    match install_debug_extension(&root) {
                        Ok(()) => self.console.info(
                            "Installed the Umbara Luau Debugger in VS Code: press Play, then \
                             Run > Start Debugging (Attach to Umbara)",
                        ),
                        Err(e) => self.console.warn(format!(
                            "The debugger's extension couldn't be installed in VS Code: {e}"
                        )),
                    }
                }
            }
            Err(e) => self.console.error(e),
        }
    }

    /// The project's input actions asset: the one Project Settings names, or the first in
    /// the project.
    fn input_actions_path(&self) -> Option<PathBuf> {
        let chosen = self
            .project
            .as_ref()
            .map(|p| p.input_system.actions.clone())
            .filter(|g| !g.is_empty())
            .and_then(|g| self.db.path(&g).map(Path::to_owned));
        chosen.or_else(|| {
            self.db
                .of_kind(AssetKind::InputActions)
                .next()
                .map(|a| a.path.clone())
        })
    }

    /// Opens a script in the editor Preferences name, at `line` if given.
    fn open_script(&mut self, path: &Path, line: Option<u32>) {
        // A visual script: in its window, at the node that made the line.
        if path.extension().is_some_and(|e| e == "uscriptgraph") {
            match self.script_graph.open(path) {
                Ok(()) => {
                    if let Some(l) = line {
                        self.script_graph.show_line(l as usize);
                    }
                }
                Err(e) => self.console.error(e),
            }
            return;
        }
        if let Err(e) = self.prefs.open_script(path, line) {
            self.console.error(e);
        }
    }

    /// The project's tags and layer names (the default ones without a project).
    fn tags_and_layers(&self) -> TagsAndLayers {
        self.project
            .as_ref()
            .map(|p| p.tags_and_layers.clone())
            .unwrap_or_default()
    }

    /// The project's input actions (the default ones if it has none, or they can't be read).
    fn input_actions(&mut self) -> umbara_script::InputActions {
        let Some(path) = self.input_actions_path() else {
            return umbara_script::InputActions::default();
        };
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| umbara_script::InputActions::from_ron(&t))
        {
            Ok(a) => a,
            Err(e) => {
                self.console.error(format!(
                    "{}: {e} (using the default actions)",
                    path.display()
                ));
                umbara_script::InputActions::default()
            }
        }
    }

    /// The Input Actions window, with what was pressed this frame for Listen.
    fn open_shader_graph(&mut self, path: &Path) {
        if let Err(e) = self.graph_editor.open(path) {
            self.console.error(e);
        }
    }

    /// The Animator tab on controller `path`.
    fn open_animator(&mut self, path: &Path) {
        let guid = self.db.guid(path).map(str::to_owned).unwrap_or_default();
        match self.animator_graph.open(path, &guid) {
            Ok(()) => {
                self.animator_followed = Some(self.selection.primary());
                self.center = Center::Animator;
                self.show_area(Area::Center);
            }
            Err(e) => self.console.error(e),
        }
    }

    /// Window > Animator: its tab, showing the selected entity's controller (or the
    /// controller being inspected, or what to do).
    fn open_animator_window(&mut self) {
        let inspected = self
            .inspected_asset
            .clone()
            .filter(|p| AssetKind::of(p) == AssetKind::Animator && self.selection.is_empty());
        match inspected {
            Some(path) => self.open_animator(&path),
            None => {
                self.animator_graph.open = true;
                // Looked at again: the selection's controller.
                self.animator_followed = None;
                self.center = Center::Animator;
                self.show_area(Area::Center);
            }
        }
    }

    /// The controller of entity `e`'s Animator, if it has one with a controller.
    fn controller_of(&self, e: Entity) -> Option<PathBuf> {
        let a = self.scene.get::<umbara_scene::components::Animator>(e)?;
        self.db.path(a.controller.guid()).map(Path::to_owned)
    }

    /// The Animator tab follows the selection: an entity selected shows its Animator's
    /// controller, or what to do when it has none.
    fn follow_animator_selection(&mut self) {
        let selected = self.selection.primary();
        if self.animator_followed == Some(selected) {
            return;
        }
        self.animator_followed = Some(selected);
        let Some(e) = selected else {
            return;
        };
        match self.controller_of(e) {
            Some(path) if self.animator_graph.path() == Some(path.as_path()) => {}
            Some(path) => {
                let guid = self.db.guid(&path).map(str::to_owned).unwrap_or_default();
                if let Err(err) = self.animator_graph.open(&path, &guid) {
                    self.console.error(err);
                }
            }
            None => self.animator_graph.clear(),
        }
    }

    /// The Animator tab with no controller: what to do, and a button making one for the
    /// selected entity (with an Animator to play it).
    fn animator_empty_ui(&mut self, ui: &mut Ui) {
        use umbara_scene::components::{Animator, AnimatorRef};
        let Some(e) = self.selection.primary() else {
            crate::animator_graph::empty_page(
                ui,
                "Select an entity with an Animator to see its controller here.",
                "Or double-click an animator controller in the Project panel.",
                None,
            );
            return;
        };
        let name = self.scene.name(e);
        let animator = self.scene.get::<Animator>(e);
        let text = if animator.is_some() {
            format!("{name}'s Animator has no controller.")
        } else {
            format!("{name} has no Animator.")
        };
        if self.playing.is_some() {
            crate::animator_graph::empty_page(ui, &text, "Stop the game to make one.", None);
            return;
        }
        let hint = if animator.is_some() {
            "Create one: an animator controller in Assets/Animations, given to its Animator."
        } else {
            "Create one: an animator controller in Assets/Animations, played by an Animator \
             component added to it."
        };
        if !crate::animator_graph::empty_page(ui, &text, hint, Some("Create Animator Controller")) {
            return;
        }
        let path = crate::animator_graph::new_animation_path(self.db.root(), &name, "uanimator");
        let text = umbara_scene::animator::AnimatorController::default().to_ron();
        match umbara_assets::write_new_asset(&path, &text) {
            Ok(guid) => {
                let mut a = animator.unwrap_or_default();
                a.controller = AnimatorRef::new(&guid);
                self.scene.insert(e, a);
                self.refresh_assets();
                if let Err(err) = self.animator_graph.open(&path, &guid) {
                    self.console.error(err);
                }
            }
            Err(err) => self.console.error(err),
        }
    }

    /// The Animator tab: while the game plays, the selected entity's Animator shows in it;
    /// a saved controller is read again.
    fn animator_graph_ui(&mut self, ui: &mut Ui) {
        self.follow_animator_selection();
        if self.animator_graph.path().is_none() {
            self.animator_empty_ui(ui);
            return;
        }
        let live = self
            .playing
            .as_ref()
            .and_then(|p| p.runtime.as_ref())
            .zip(self.selection.primary())
            .and_then(|(rt, e)| rt.animator_live(self.scene.id(e)));
        let tags = self.tags_and_layers();
        let light_layers = self.light_layer_names();
        let mut ictx = inspector::Context {
            db: &self.db,
            cache: &mut self.cache,
            scripts: &mut self.script_fields,
            clipboard: &mut self.component_clipboard,
            tags: &tags,
            light_layers: light_layers.clone(),
            entities: Default::default(),
            gpu: None,
            pending: None,
            file_edits: Vec::new(),
            mixed: Vec::new(),
            prefix: String::new(),
            events: Default::default(),
            view_camera: None,
            euler_edits: Vec::new(),
        };
        let (saved, error) = self.animator_graph.ui(ui, &mut ictx, live.as_ref());
        let edits = std::mem::take(&mut ictx.file_edits);
        for (path, before) in edits.into_iter().chain(
            std::mem::take(&mut self.animator_graph.written)
                .into_iter()
                .map(|(p, b)| (p, b.map(String::into_bytes))),
        ) {
            self.history.touch_file_bytes(&path, before);
        }
        if let Some(e) = error {
            self.console.error(e);
        }
        if let Some(path) = saved {
            if let Some(guid) = self.db.guid(&path).map(str::to_owned) {
                self.cache.invalidate(&[guid]);
            }
            self.refresh_assets();
        }
    }

    /// What a graph editor's window fills maximized: the editor's panels, all of them.
    fn graph_work_rect(&self, ctx: &egui::Context) -> egui::Rect {
        let r = self
            .areas
            .iter()
            .fold(egui::Rect::NOTHING, |all, (_, r)| all.union(*r));
        if r.is_positive() {
            r
        } else {
            ctx.content_rect()
        }
    }

    /// The visual script window; a saved script is read again (a playing game takes it).
    fn script_graph_ui(&mut self, ctx: &egui::Context) {
        let work = self.graph_work_rect(ctx);
        let (saved, error) = self.script_graph.ui(ctx, work);
        for (path, before) in std::mem::take(&mut self.script_graph.written) {
            self.history.touch_file(&path, before);
        }
        if let Some(e) = error {
            self.console.error(e);
        }
        if saved.is_some() {
            self.refresh_assets();
        }
    }

    /// The shader graph window; a saved graph is read again (its materials change at once).
    fn graph_editor_ui(&mut self, ctx: &egui::Context) {
        let work = self.graph_work_rect(ctx);
        // The preview's material: the graph's shader, its properties as they come.
        let shown = self
            .graph_editor
            .previewed()
            .and_then(|(path, surface)| Some((self.db.guid(path)?.to_owned(), surface)));
        let material = shown.map(|(guid, surface)| {
            let name = format!("{}graph-preview:{guid}", umbara_assets::generated::PREFIX);
            if self.graph_preview_for.as_ref() != Some(&(guid.clone(), surface)) {
                umbara_assets::generated::set_material(
                    &name,
                    umbara_assets::MaterialData {
                        shader: guid.clone(),
                        surface,
                        ..Default::default()
                    },
                );
                self.graph_preview_for = Some((guid, surface));
            }
            name
        });
        let graphics = self.graphics_settings();
        let (db, cache, preview) = (&self.db, &mut self.cache, &mut self.graph_preview);
        let mut gpu = self.gpu.as_mut();
        let mut draw = |ui: &mut Ui| {
            if let Some(m) = &material {
                let mut assets = Assets {
                    db,
                    cache: &mut *cache,
                    graphics: &graphics,
                };
                preview.sphere_ui(ui, &mut assets, gpu.as_deref_mut(), m);
            }
        };
        let (saved, error) = self.graph_editor.ui(ctx, work, &mut draw);
        for (path, before) in std::mem::take(&mut self.graph_editor.written) {
            self.history.touch_file(&path, before);
        }
        if let Some(e) = error {
            self.console.error(e);
        }
        if saved.is_some() {
            self.refresh_assets();
        }
    }

    fn input_editor_ui(&mut self, ctx: &egui::Context) {
        if !self.input_editor.open {
            return;
        }
        let mut pressed = ctx.input(|i| {
            let mut input = umbara_script::Input::default();
            for e in &i.events {
                match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        ..
                    } => {
                        input.pressed.insert(key_name(*key));
                    }
                    egui::Event::PointerButton {
                        button,
                        pressed: true,
                        ..
                    } => {
                        let n = match button {
                            egui::PointerButton::Primary => 0,
                            egui::PointerButton::Secondary => 1,
                            egui::PointerButton::Middle => 2,
                            _ => continue,
                        };
                        input.pressed.insert(format!("mouse{n}"));
                    }
                    _ => {}
                }
            }
            input
        });
        // Mouse clicks are the window's own unless a key was pressed: clicks only bind
        // through the menus.
        pressed.pressed.retain(|k| !k.starts_with("mouse"));
        if self.playing.is_none() {
            self.gamepads
                .get_or_insert_with(umbara_runtime::Gamepads::new)
                .poll(&mut pressed);
        }
        if let Some(e) = self.input_editor.ui(ctx, &pressed) {
            self.console.error(e);
        }
        for (path, before) in std::mem::take(&mut self.input_editor.written) {
            self.history.touch_file(&path, before);
        }
    }

    /// Edit > Project Settings: which input actions the project uses.
    fn project_settings_ui(&mut self, ctx: &egui::Context) {
        if !self.project_settings {
            return;
        }
        let t = Tokens::get(ctx);
        let assets: Vec<(String, String, PathBuf)> = self
            .db
            .of_kind(AssetKind::InputActions)
            .map(|a| (a.guid.clone(), a.name(), a.path.clone()))
            .collect();
        let current = self.input_actions_path();
        let tags = self.tags_and_layers();
        let light_layers = self.light_layer_names();
        let mut ictx = inspector::Context {
            db: &self.db,
            cache: &mut self.cache,
            scripts: &mut self.script_fields,
            clipboard: &mut self.component_clipboard,
            tags: &tags,
            light_layers: light_layers.clone(),
            entities: Default::default(),
            gpu: None,
            pending: None,
            file_edits: Vec::new(),
            mixed: Vec::new(),
            prefix: String::new(),
            events: Default::default(),
            view_camera: None,
            euler_edits: Vec::new(),
        };
        let Some(project) = &mut self.project else {
            return;
        };
        let mut open = true;
        let mut changed = false;
        let mut edit = None;
        let mut create = false;
        let mut errors: Vec<String> = Vec::new();
        let page = &mut self.settings_page;
        let new_tag = &mut self.new_tag;
        egui::Window::new("Project Settings")
            // In the middle of the editor, not over its panels' corner.
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .default_size(vec2(720.0, 460.0))
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    // The sections on the left, as a list.
                    ui.vertical(|ui| {
                        ui.set_width(150.0);
                        for (p, label) in [
                            (SettingsPage::Graphics, "Graphics"),
                            (SettingsPage::Physics, "Physics"),
                            (SettingsPage::Input, "Input"),
                            (SettingsPage::TagsAndLayers, "Tags and Layers"),
                        ] {
                            let r = ui.add_sized(
                                vec2(150.0, 26.0),
                                egui::Button::selectable(*page == p, label),
                            );
                            if r.clicked() {
                                *page = p;
                            }
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_min_width(480.0);
                        match *page {
                            SettingsPage::Graphics => {
                                ui.label(RichText::new("Graphics").font(theme::semibold(14.0)));
                                ui.label(
                                    RichText::new(
                                        "How the game is drawn: the share of the screen's resolution it is \
                                         drawn at and how it is brought up to the screen, shadows and \
                                         reflection probes, and the post-processing profile under every \
                                         volume (anti-aliasing and ambient occlusion are in profiles). \
                                         Built games carry these, and scripts can change them (Graphics).",
                                    )
                                    .size(11.5)
                                    .color(t.text_faint),
                                );
                                ui.add_space(8.0);
                                changed |= crate::asset_inspector::settings_asset_row(
                                    ui,
                                    "Settings Asset",
                                    &mut project.settings.graphics,
                                    inspector::Kind::GraphicsSettings,
                                    &mut ictx,
                                );
                                ui.add_space(4.0);
                                errors.extend(crate::asset_inspector::graphics_ui(
                                    ui,
                                    &project.settings.graphics,
                                    &mut ictx,
                                ));
                            }
                            SettingsPage::Physics => {
                                ui.label(RichText::new("Physics").font(theme::semibold(14.0)));
                                ui.label(
                                    RichText::new(
                                        "Gravity, how often physics steps, and which layers collide \
                                         with which (an entity's layer is set at the top of the \
                                         Inspector).",
                                    )
                                    .size(11.5)
                                    .color(t.text_faint),
                                );
                                ui.add_space(8.0);
                                changed |= crate::asset_inspector::settings_asset_row(
                                    ui,
                                    "Settings Asset",
                                    &mut project.settings.physics,
                                    inspector::Kind::PhysicsSettings,
                                    &mut ictx,
                                );
                                ui.add_space(4.0);
                                errors.extend(crate::asset_inspector::physics_ui(
                                    ui,
                                    &project.settings.physics,
                                    &mut ictx,
                                ));
                            }
                            SettingsPage::Input => {
                                    ui.label(RichText::new("Input").font(theme::semibold(14.0)));
                                    ui.label(
                                        RichText::new(
                                            "The input actions scripts read (Input.read, Input.pressed…): action \
                                             maps, actions and their bindings.",
                                        )
                                        .size(11.5)
                                        .color(t.text_faint),
                                    );
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.label("Actions asset");
                                        let shown = current.as_ref().and_then(|p| p.file_name()).map_or_else(
                                            || "Default actions".to_owned(),
                                            |n| n.to_string_lossy().into_owned(),
                                        );
                                        widgets::combo("input-asset")
                                            .selected_text(shown)
                                            .width(220.0)
                                            .show_ui(ui, |ui| {
                                                for (guid, name, _) in &assets {
                                                    if ui
                                                        .selectable_label(project.input_system.actions == *guid, name)
                                                        .clicked()
                                                    {
                                                        project.input_system.actions.clone_from(guid);
                                                        changed = true;
                                                    }
                                                }
                                            });
                                        if let Some(p) = &current
                                            && ui.button("Edit…").clicked()
                                        {
                                            edit = Some(p.clone());
                                        }
                                        if current.is_none() && ui.button("Create").clicked() {
                                            create = true;
                                        }
                                    });
                            }
                            SettingsPage::TagsAndLayers => {
                                changed |= tags_and_layers_ui(
                                    ui,
                                    &mut project.tags_and_layers,
                                    new_tag,
                                    &t,
                                );
                            }
                        }
                    });
                });
            });
        crate::widgets::close_hover(ctx, crate::widgets::window_id("Project Settings"));
        // Settings assets edited here can be undone too.
        for (path, before) in std::mem::take(&mut ictx.file_edits) {
            self.history.touch_file_bytes(&path, before);
        }
        self.project_settings = open;
        if changed && let Err(e) = project.save_build_settings() {
            self.console.error(e);
        }
        for e in errors {
            self.console.error(e);
        }
        if create {
            let dir = project.assets().join(crate::project::SETTINGS_DIR);
            let path = dir.join("Input.uinput");
            let text = umbara_script::InputActions::default()
                .to_ron()
                .unwrap_or_default();
            match std::fs::create_dir_all(&dir)
                .and_then(|()| umbara_assets::write_atomic(&path, text))
            {
                Ok(()) => {
                    self.refresh_assets();
                    edit = Some(path);
                }
                Err(e) => self.console.error(format!("{}: {e}", path.display())),
            }
        }
        if let Some(p) = edit
            && let Err(e) = self.input_editor.open(&p)
        {
            self.console.error(e);
        }
    }

    /// The project's graphics settings, from its settings asset (the defaults without one).
    /// The light layers' names when they're on in the graphics settings (empty: off).
    fn light_layer_names(&mut self) -> Vec<String> {
        let g = self.graphics_settings();
        if g.light_layers {
            (0..umbara_scene::settings::LIGHT_LAYERS)
                .map(|i| g.light_layer_name(i))
                .collect()
        } else {
            Vec::new()
        }
    }

    fn graphics_settings(&mut self) -> umbara_scene::settings::GraphicsSettings {
        let guid = self
            .project
            .as_ref()
            .map(|p| p.settings.graphics.clone())
            .unwrap_or_default();
        let text = self.cache.text(&self.db, &guid);
        // Read again only when the asset's text did (the cache's copy is a new one then).
        if let (Some(t), Some((seen, g))) = (&text, &self.graphics_read)
            && Arc::ptr_eq(t, seen)
        {
            return g.clone();
        }
        let read = text
            .as_ref()
            .and_then(|t| umbara_scene::settings::GraphicsSettings::from_ron(t).ok())
            .unwrap_or_default();
        self.graphics_read = text.map(|t| (t, read.clone()));
        read
    }

    /// The project's physics settings, from its settings asset (the defaults without one).
    fn physics_settings(&mut self) -> umbara_scene::settings::PhysicsSettings {
        let guid = self
            .project
            .as_ref()
            .map(|p| p.settings.physics.clone())
            .unwrap_or_default();
        let text = self.cache.text(&self.db, &guid);
        if let (Some(t), Some((seen, p))) = (&text, &self.physics_read)
            && Arc::ptr_eq(t, seen)
        {
            return p.clone();
        }
        let read = text
            .as_ref()
            .and_then(|t| umbara_scene::settings::PhysicsSettings::from_ron(t).ok())
            .unwrap_or_default();
        self.physics_read = text.map(|t| (t, read.clone()));
        read
    }

    /// A built-in shader (`key`) copied beside `material` as a project shader, which the
    /// material then uses (undoable: the material goes back; the copy stays).
    pub fn copy_builtin_shader(&mut self, material: &Path, key: &str) {
        let Some((_, name, source)) = umbara_assets::shader::BUILTIN_SHADERS
            .iter()
            .find(|(k, _, _)| *k == key)
        else {
            return;
        };
        let dir = material.parent().unwrap_or(material);
        let path = project_browser::unique(dir, name, "ushader");
        let result = (|| -> Result<(), String> {
            let before = std::fs::read_to_string(material).map_err(|e| e.to_string())?;
            let mut m = umbara_assets::MaterialData::from_ron(&before)?;
            m.shader = umbara_assets::write_new_asset(&path, source)?;
            self.history.touch_file(material, Some(before));
            umbara_assets::write_atomic(material, m.to_ron()?).map_err(|e| e.to_string())?;
            self.history.label(format!("Copy {name} Shader to Project"));
            Ok(())
        })();
        self.refresh_assets();
        if let Some(g) = self.db.guid(material).map(str::to_owned) {
            self.cache.invalidate(&[g]);
        }
        match result {
            Ok(()) => self.console.info(format!(
                "Copied the {name} shader to {}: the material uses the copy",
                path.strip_prefix(self.db.root()).unwrap_or(&path).display()
            )),
            Err(e) => self.console.error(format!("{}: {e}", material.display())),
        }
    }

    /// The Scene view culled as a camera there would be, while the Occlusion Culling tab is
    /// open and says so; with a camera selected, as that camera: only what it draws (its
    /// occlusion cell and its frustum, at 16:9).
    fn occlusion_preview(&mut self) {
        let on = self.occlusion_tab && self.occlusion.visualize;
        let camera = if on {
            self.selected_camera_view()
        } else {
            None
        };
        if let Some(g) = self.gpu.as_mut() {
            g.set_occlusion_preview(on);
            g.set_occlusion_camera(camera);
        }
    }

    /// Whether the Scene view is culled as a camera would be (the Occlusion Culling tab open,
    /// Visualize on), and the camera it culls as, if one is selected.
    pub fn occlusion_preview_state(&self) -> (bool, Option<String>) {
        let on = self.occlusion_tab && self.occlusion.visualize;
        let camera = self
            .selected_camera_view()
            .and(self.selection.primary())
            .map(|e| self.scene.name(e));
        (on, camera)
    }

    /// The selected camera's place and view-projection, if a camera is selected.
    fn selected_camera_view(&self) -> Option<(Vec3, glam::Mat4)> {
        let e = self.selection.primary()?;
        let cam = self.scene.get::<umbara_scene::components::Camera>(e)?;
        let world = self.scene.global_matrix(e);
        let cv =
            umbara_scene::camera::CameraView::new(&cam, world, [16.0, 9.0], [0.0, 0.0, 1.0, 1.0])?;
        Some((world.w_axis.truncate(), cv.proj * cv.view))
    }

    /// Window > Occlusion Culling's tab: its settings (undoable), and baking with the
    /// editor's GPU.
    fn occlusion_panel(&mut self, ui: &mut Ui) {
        use crate::occlusion::Action;
        if self.playing.is_none() && !self.timeline.previewing() {
            self.history.touch_settings(&self.scene);
        }
        let data = &self.scene.settings.occlusion.data;
        let baked = (!data.is_none()).then(|| {
            self.db.path(data.guid()).map_or_else(
                || "missing".to_owned(),
                |p| {
                    p.strip_prefix(self.db.root())
                        .unwrap_or(p)
                        .display()
                        .to_string()
                },
            )
        });
        let culled = self.gpu.as_ref().map(Gpu::scene_occlusion_culled);
        let camera = self
            .selected_camera_view()
            .and(self.selection.primary())
            .map(|e| self.scene.name(e));
        let guid = self.scene.settings.occlusion.data.guid().to_owned();
        let line = self.bake_line(BakeKind::Occlusion, &guid);
        self.occlusion.baking = self.bake_progress(BakeKind::Occlusion);
        match self.occlusion.ui(
            ui,
            &mut self.scene,
            baked.as_deref(),
            &line,
            culled,
            camera.as_deref(),
        ) {
            Some(Action::Bake) => {
                if let Err(e) = self.bake_occlusion() {
                    self.console.error(format!("Occlusion culling: {e}"));
                    self.occlusion.last = Some(Err(e));
                }
            }
            Some(Action::Cancel) => self.cancel_bake(BakeKind::Occlusion),
            Some(Action::Clear) => {
                self.scene.settings.occlusion.data = Default::default();
                self.history.label("Clear Occlusion Culling");
                self.occlusion.last = None;
            }
            None => {}
        }
    }

    /// Starts baking the scene's occlusion culling with the editor's GPU, on a thread of its
    /// own, into "<scene> Occlusion.uocc" beside it (see [`App::poll_bakes`]).
    fn bake_occlusion(&mut self) -> Result<(), String> {
        let scene_path = self.bake_checks(
            BakeKind::Occlusion,
            "Save the scene before baking its occlusion culling",
        )?;
        let o = &self.scene.settings.occlusion;
        let settings = umbara_runtime::occlusion::BakeSettings {
            cell: o.cell_size,
            resolution: o.resolution,
        };
        let started = std::time::Instant::now();
        let prepared =
            umbara_runtime::occlusion::prepare(&self.scene, &self.db, &mut self.cache, settings)?;
        let Some(gpu) = self.gpu.as_ref() else {
            return Err("Baking needs the GPU".to_owned());
        };
        let (device, queue) = gpu.device_queue();
        let (device, queue) = (device.clone(), queue.clone());
        let stem = scene_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file = scene_path.with_file_name(format!("{stem} Occlusion.uocc"));
        self.start_bake(BakeKind::Occlusion, scene_path, file, move |progress| {
            let data = prepared.bake(&device, &queue, &mut |done, all| progress.tell(done, all))?;
            let bytes = data.to_bytes();
            let (cells, _) = prepared.cells();
            let text = format!(
                "Baked {cells} cells in {:.1} s: {} occluder triangles, {} occludees, {} \
                 different sets seen ({} KB)",
                started.elapsed().as_secs_f64(),
                prepared.occluders(),
                prepared.occludees(),
                data.sets.len(),
                bytes.len() / 1024
            );
            Ok((bytes, text))
        })
    }

    /// Window > Navigation's tab: its settings (undoable), and baking.
    fn navigation_panel(&mut self, ui: &mut Ui) {
        use crate::navigation::Action;
        if self.playing.is_none() && !self.timeline.previewing() {
            self.history.touch_settings(&self.scene);
        }
        let data = &self.scene.settings.navigation.data;
        let baked = (!data.is_none()).then(|| {
            self.db.path(data.guid()).map_or_else(
                || "missing".to_owned(),
                |p| {
                    p.strip_prefix(self.db.root())
                        .unwrap_or(p)
                        .display()
                        .to_string()
                },
            )
        });
        self.scene_navmesh();
        let tags = self.tags_and_layers();
        let guid = self.scene.settings.navigation.data.guid().to_owned();
        let line = self.bake_line(BakeKind::Navigation, &guid);
        self.navigation.baking = self.bake_progress(BakeKind::Navigation);
        match self
            .navigation
            .ui(ui, &mut self.scene, baked.as_deref(), &line, &tags)
        {
            Some(Action::Bake) => {
                if let Err(e) = self.bake_navmesh() {
                    self.console.error(format!("Navigation: {e}"));
                    self.navigation.last = Some(Err(e));
                }
            }
            Some(Action::Cancel) => self.cancel_bake(BakeKind::Navigation),
            Some(Action::Clear) => {
                self.scene.settings.navigation.data = Default::default();
                self.history.label("Clear Navigation");
                self.navigation.last = None;
                self.navigation.mesh = None;
            }
            None => {}
        }
    }

    /// The scene's baked navmesh, read again when it changed (for the Scene view to draw).
    pub fn scene_navmesh(&mut self) -> Option<std::sync::Arc<umbara_nav::NavMesh>> {
        let guid = self.scene.settings.navigation.data.guid().to_owned();
        if guid.is_empty() {
            self.navigation.mesh = None;
            return None;
        }
        let modified = self
            .db
            .path(&guid)
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        let fresh = self
            .navigation
            .mesh
            .as_ref()
            .is_some_and(|(g, t, _)| *g == guid && *t == modified);
        if !fresh {
            if self.navigation.failed == Some((guid.clone(), modified)) {
                return None;
            }
            let mesh = umbara_assets::AssetSource::load_navmesh(&self.db, &guid)
                .and_then(|b| umbara_nav::NavMesh::from_bytes(&b));
            match mesh {
                Ok(m) => self.navigation.mesh = Some((guid, modified, std::sync::Arc::new(m))),
                Err(e) => {
                    self.navigation.mesh = None;
                    self.navigation.failed = Some((guid, modified));
                    self.console.warn(format!("Navigation: {e}"));
                    return None;
                }
            }
        }
        self.navigation.mesh.as_ref().map(|(.., m)| m.clone())
    }

    /// Starts baking the scene's navmesh on a thread of its own, into "<scene> NavMesh.unav"
    /// beside it (see [`App::poll_bakes`]).
    fn bake_navmesh(&mut self) -> Result<(), String> {
        let scene_path = self.bake_checks(
            BakeKind::Navigation,
            "Save the scene before baking its navmesh",
        )?;
        let started = std::time::Instant::now();
        let prepared = umbara_runtime::navigation::prepare(&self.scene, &self.db, &mut self.cache)?;
        let file = umbara_runtime::navigation::file_for(&scene_path);
        self.start_bake(BakeKind::Navigation, scene_path, file, move |progress| {
            let mesh = prepared.bake(&|done, all| progress.tell(done, all))?;
            let bytes = mesh.to_bytes();
            let text = format!(
                "Baked in {:.2} s: {} ({} KB)",
                started.elapsed().as_secs_f64(),
                umbara_runtime::navigation::summary(&mesh),
                bytes.len() / 1024
            );
            Ok((bytes, text))
        })
    }

    /// The scene's file, if a bake of `kind` can start now (`unsaved`: why not without one).
    fn bake_checks(&self, kind: BakeKind, unsaved: &str) -> Result<PathBuf, String> {
        if self.playing.is_some() {
            return Err(PLAYING_BAKE.to_owned());
        }
        if self.bake_jobs.iter().any(|j| j.kind == kind) {
            return Err("It's baking already".to_owned());
        }
        if self.cache.import_progress().is_some() {
            return Err("Assets are still importing: bake once they're done".to_owned());
        }
        self.scene_path.clone().ok_or_else(|| unsaved.to_owned())
    }

    /// Runs `bake` on a thread of its own for the scene open now (`scene`): told how far along
    /// it is by the bake, given as it goes, it makes its file's bytes and says what it baked.
    /// The file goes to `file`, and the scene is pointed at it, once it's done
    /// ([`App::poll_bakes`]).
    fn start_bake(
        &mut self,
        kind: BakeKind,
        scene: PathBuf,
        file: PathBuf,
        bake: impl FnOnce(&BakeProgress) -> Baked + Send + 'static,
    ) -> Result<(), String> {
        let progress = std::sync::Arc::new(BakeProgress::default());
        let told = progress.clone();
        let thread = std::thread::Builder::new()
            .name("bake".to_owned())
            .spawn(move || bake(&told))
            .map_err(|e| e.to_string())?;
        self.bake_jobs.push(BakeJob {
            kind,
            thread: Some(thread),
            progress,
            project: self.project.as_ref().map(|p| p.root.clone()),
            scene,
            file,
            print: crate::bake_state::fingerprint(&self.scene, kind),
        });
        self.set_bake_said(kind, None);
        Ok(())
    }

    /// How far along the bake of `kind` running is, if one is.
    fn bake_progress(&self, kind: BakeKind) -> Option<std::sync::Arc<BakeProgress>> {
        self.bake_jobs
            .iter()
            .find(|j| j.kind == kind)
            .map(|j| j.progress.clone())
    }

    /// The bake of `kind` running stops (Cancel in its tab).
    fn cancel_bake(&mut self, kind: BakeKind) {
        for job in self.bake_jobs.iter().filter(|j| j.kind == kind) {
            job.progress.cancel();
        }
    }

    /// The bakes running stop, and nothing they made is kept: `why`, as the console says.
    fn cancel_bakes(&mut self, why: &str) {
        for job in std::mem::take(&mut self.bake_jobs) {
            self.console.warn(format!(
                "{}: the bake was cancelled ({why})",
                bake_name(job.kind)
            ));
        }
    }

    /// What the tab of `kind` says of its last bake.
    fn set_bake_said(&mut self, kind: BakeKind, said: Option<Result<String, String>>) {
        match kind {
            BakeKind::Occlusion => self.occlusion.last = said,
            BakeKind::Navigation => self.navigation.last = said,
            // Baked on the editor's thread, saying so itself.
            BakeKind::Lightmaps => {}
        }
    }

    /// Once a frame: the bakes done put in the scene they were made for (once the game has
    /// stopped and the Animation window has ended its preview, which put back the scene as it
    /// was); those whose scene or project isn't open any more cancelled.
    fn poll_bakes(&mut self, ctx: &egui::Context) {
        let project = self.project.as_ref().map(|p| p.root.clone());
        let mut k = 0;
        while k < self.bake_jobs.len() {
            let job = &self.bake_jobs[k];
            if job.project != project || self.scene_path.as_ref() != Some(&job.scene) {
                let job = self.bake_jobs.remove(k);
                self.console.warn(format!(
                    "{}: the bake was cancelled (its scene isn't open any more)",
                    bake_name(job.kind)
                ));
                continue;
            }
            let done = job.thread.as_ref().is_none_or(|t| t.is_finished());
            if !done || self.playing.is_some() || self.timeline.previewing() {
                ctx.request_repaint_after(Duration::from_millis(100));
                k += 1;
                continue;
            }
            let mut job = self.bake_jobs.remove(k);
            let made = job.thread.take().map_or_else(
                || Err("the bake didn't start".to_owned()),
                |t| {
                    t.join()
                        .unwrap_or_else(|_| Err("the bake stopped unexpectedly".to_owned()))
                },
            );
            let said = if job.progress.cancelled() {
                Err("Cancelled".to_owned())
            } else {
                let said = made.and_then(|(bytes, text)| self.apply_bake(&job, &bytes, text));
                if let Err(e) = &said {
                    self.console.error(format!("{}: {e}", bake_name(job.kind)));
                }
                said
            };
            self.set_bake_said(job.kind, Some(said));
        }
    }

    /// A bake done: its file written, and the scene pointed at it (undoably). What it says.
    fn apply_bake(&mut self, job: &BakeJob, bytes: &[u8], text: String) -> Result<String, String> {
        umbara_assets::write_atomic(&job.file, bytes)
            .map_err(|e| format!("{}: {e}", job.file.display()))?;
        if job.kind == BakeKind::Occlusion
            && let Some(gpu) = self.gpu.as_mut()
        {
            gpu.forget_occlusion();
        }
        self.refresh_assets();
        let guid = self
            .db
            .guid(&job.file)
            .map(str::to_owned)
            .ok_or_else(|| format!("{}: not an asset", job.file.display()))?;
        self.history.touch_settings(&self.scene);
        match job.kind {
            BakeKind::Occlusion => {
                self.scene.settings.occlusion.data =
                    umbara_scene::components::OcclusionRef::new(guid.clone());
                self.history.label("Bake Occlusion Culling");
            }
            BakeKind::Navigation => {
                self.scene.settings.navigation.data =
                    umbara_scene::components::NavMeshRef::new(guid.clone());
                self.history.label("Bake Navigation");
            }
            BakeKind::Lightmaps => {}
        }
        self.bakes.baked_from(job.kind, &guid, job.print);
        self.console.info(text.clone());
        Ok(text)
    }

    /// Window > Impostor Generator, shown.
    /// Window > Animator.
    pub fn open_animator_tab(&mut self) {
        self.open_animator_window();
    }

    /// Window > Animation.
    pub fn open_animation_tab(&mut self) {
        self.open_bottom_tab(Bottom::Animation);
    }

    /// What the Animator tab shows: its controller's file.
    pub fn animator_tab_controller(&self) -> Option<&Path> {
        self.animator_graph
            .open
            .then(|| self.animator_graph.path())
            .flatten()
    }

    pub fn open_impostor_generator(&mut self) {
        self.impostor_window.open = true;
    }

    /// What the Hierarchy's search box holds, set (for tests).
    pub fn set_hierarchy_filter(&mut self, text: &str) {
        self.hierarchy.filter = text.to_owned();
    }

    /// The file or folder selected in the Project panel.
    pub fn project_selected(&self) -> Option<&Path> {
        self.browser.selected()
    }

    /// The keys a command (by its id, `edit.duplicate`) has now.
    pub fn shortcut_text(&self, id: &str) -> Option<String> {
        let map = self.prefs.keymap();
        crate::shortcuts::Command::ALL
            .iter()
            .find(|c| c.id() == id)
            .map(|&c| map.text(c))
    }

    /// Writes the package the Export Package window shows to `out` (as its Export… does, the
    /// file picked).
    pub fn export_package_to(&mut self, ctx: &egui::Context, out: &Path) {
        let action = self.pkg_export.export_to(ctx, &self.db, out);
        self.package_action(action);
    }

    /// How many frames the Profiler keeps.
    pub fn profiler_frames(&self) -> usize {
        self.profiler.frame_count()
    }

    /// The open scene's baked occlusion culling, if it has one.
    pub fn scene_occlusion(&self) -> Option<String> {
        let g = &self.scene.settings.occlusion.data.0;
        (!g.is_empty()).then(|| g.clone())
    }

    /// Every line the Console shows, oldest first.
    pub fn console_lines(&self) -> Vec<String> {
        self.console
            .entries()
            .iter()
            .map(|e| e.text.clone())
            .collect()
    }

    /// The folder the New Project dialog makes the project in (as its Browse… sets it).
    pub fn set_new_project_location(&mut self, dir: &Path) {
        if let Some(np) = &mut self.new_project {
            np.location = dir.to_owned();
        }
    }

    /// Where the interface element `name` shows in the Game view while playing (its middle).
    pub fn game_point_of(&self, name: &str) -> Option<egui::Pos2> {
        let view = self.game_rect?;
        let p = self.playing.as_ref()?;
        let e = self.scene.find(name)?;
        let items = umbara_runtime::ui::layout(&self.scene, [view.width(), view.height()], &p.ui);
        let item = items.iter().find(|i| i.entity == e)?;
        Some(view.min + item.rect.center().to_vec2())
    }

    /// Logs an error to the Console (as the editor does when something fails).
    pub fn log_error(&mut self, text: &str) {
        self.console.error(text);
    }

    /// Types into the Project panel's search box.
    pub fn set_project_filter(&mut self, text: &str) {
        self.browser.set_search(text);
    }

    /// The errors the Console shows.
    pub fn console_errors(&self) -> Vec<String> {
        self.console
            .entries()
            .iter()
            .filter(|e| e.level == crate::console::Level::Error)
            .map(|e| e.text.clone())
            .collect()
    }

    /// The open scene's name (its file's, without the extension).
    pub fn scene_title(&self) -> String {
        self.scene_path
            .as_deref()
            .map(Self::scene_name)
            .unwrap_or_default()
    }

    /// Makes what Entity > `what` makes (as the menu does: selected, undoable).
    pub fn create_entity(&mut self, what: hierarchy::Create) {
        self.create(what, None);
    }

    /// What the Impostor Generator captures.
    pub fn impostor_source(&self) -> &crate::impostor::Source {
        &self.impostor_window.source
    }

    /// Window > Impostor Generator: generating uses the editor's GPU, and what's made shows in
    /// the Project panel.
    fn impostor_ui(&mut self, ctx: &egui::Context) {
        use crate::impostor::{Captured, Source, WindowAction, WindowContext};
        if !self.impostor_window.open {
            return;
        }
        let graphics = self.graphics_settings();
        let mut assets = Assets {
            db: &self.db,
            cache: &mut self.cache,
            graphics: &graphics,
        };
        let action = self.impostor_window.ui(
            ctx,
            WindowContext {
                assets: &mut assets,
                gpu: self.gpu.as_mut(),
                scene: &self.scene,
                scene_version: self.history.version(),
            },
        );
        match action {
            Some(WindowAction::Generate) => {
                let settings = self.impostor_window.settings;
                // What it's captured from, and where what's made goes: beside the model or
                // prefab; for an entity, beside the scene (in Assets/ if it isn't saved there).
                let source = match self.impostor_window.source.clone() {
                    Source::Asset(guid) => {
                        let dir = self
                            .db
                            .path(&guid)
                            .and_then(Path::parent)
                            .map(Path::to_owned);
                        Captured::asset(&self.db, &mut self.cache, &guid)
                            .and_then(|c| Ok((c, dir.ok_or("the asset is gone")?)))
                    }
                    Source::Entity(id) => match self.scene.entity(id) {
                        Some(e) => {
                            let root = self.db.root().to_owned();
                            let dir = self
                                .scene_path
                                .as_deref()
                                .and_then(Path::parent)
                                .filter(|d| d.starts_with(&root))
                                .map_or(root, Path::to_owned);
                            Ok((Captured::entity(&self.scene, e), dir))
                        }
                        None => Err("The entity isn't in the scene any more".to_owned()),
                    },
                    Source::None => Err("Pick a model, a prefab or an entity".to_owned()),
                };
                let result = match (&self.gpu, source) {
                    (Some(gpu), Ok((source, dir))) => {
                        let (device, queue) = gpu.device_queue();
                        crate::impostor::generate(
                            &mut self.db,
                            &mut self.cache,
                            device,
                            queue,
                            &source,
                            &dir,
                            &settings,
                        )
                    }
                    (None, _) => {
                        Err("Impostors are captured with the GPU, and there's none".to_owned())
                    }
                    (_, Err(e)) => Err(e),
                };
                match &result {
                    Ok(g) => {
                        self.refresh_assets();
                        self.console.info(format!(
                            "Made the impostor {}",
                            g.prefab
                                .strip_prefix(self.db.root())
                                .unwrap_or(&g.prefab)
                                .display()
                        ));
                    }
                    Err(e) => self.console.error(format!("Impostor: {e}")),
                }
                self.impostor_window.finished(ctx, result);
            }
            Some(WindowAction::Reveal(path)) => {
                self.bottom = Bottom::Project;
                self.show_area(Area::Bottom);
                self.browser.ping(&path);
            }
            None => {}
        }
    }

    /// Window > Lighting: its tab beside the Inspector, shown.
    pub fn open_lighting(&mut self) {
        self.lighting_tab = true;
        self.right_tab = RightTab::Lighting;
        self.show_area(Area::Inspector);
    }

    /// Window > Occlusion Culling: its tab beside the Inspector, shown.
    pub fn open_occlusion(&mut self) {
        self.occlusion_tab = true;
        self.right_tab = RightTab::Occlusion;
        self.show_area(Area::Inspector);
    }

    /// Window > Navigation: its tab beside the Inspector, shown.
    pub fn open_navigation(&mut self) {
        self.navigation_tab = true;
        self.right_tab = RightTab::Navigation;
        self.show_area(Area::Inspector);
    }

    /// Window > Profiler: its tab beside the Project's, shown.
    pub fn open_profiler(&mut self) {
        self.open_bottom_tab(Bottom::Profiler);
    }

    /// Window > Animation: its tab beside the Project's, shown.
    pub fn open_animation(&mut self) {
        self.open_bottom_tab(Bottom::Animation);
    }

    /// The PKG Manager tab, beside Game.
    fn open_packages_tab(&mut self) {
        self.packages_tab = true;
        self.center = Center::Packages;
        self.pkg_manager.reload();
        self.show_area(Area::Center);
    }

    /// Export Package, on files and folders of the project (none: the window, to pick them
    /// from the Project panel).
    fn export_package(&mut self, paths: &[PathBuf]) {
        let Some(settings) = self.project.as_ref().map(|p| p.package_settings()) else {
            return;
        };
        self.pkg_export.start(&self.db, paths, settings);
    }

    /// Import Package: a `.umbarapkg` picked, shown before it's imported.
    fn import_package(&mut self) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        let Some(file) = rfd::FileDialog::new()
            .set_title("Import Package")
            .add_filter("Umbara package", &[umbara_assets::package::EXT])
            .pick_file()
        else {
            return;
        };
        self.open_package(&file, &root);
    }

    /// The package the editor was opened with, shown for importing once a project is open
    /// (until then the home screen says it's waiting).
    fn open_pending_package(&mut self) {
        if self.loading.is_some() {
            return;
        }
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        if let Some(file) = self.pending_package.take() {
            self.open_package(&file, &root);
        }
    }

    /// The package waiting for a project to be imported into, if any.
    pub fn pending_package(&self) -> Option<&Path> {
        self.pending_package.as_deref()
    }

    /// Opens `file` (a `.umbarapkg`) as the editor opened with it does: shown for importing
    /// now if a project is open, or once one is.
    pub fn open_package_file(&mut self, file: &Path) {
        self.pending_package = Some(file.to_owned());
        self.open_pending_package();
    }

    /// Whether an Import Package window is showing.
    pub fn importing_package(&self) -> bool {
        self.pkg_import.is_some()
    }

    /// Shows `file`'s Import Package window.
    pub fn open_package(&mut self, file: &Path, root: &Path) {
        let untouched = self.project.as_ref().is_some_and(|p| p.is_untouched());
        match crate::packages::ImportWindow::new(file, &self.db, root, untouched) {
            Ok(w) => self.pkg_import = Some(w),
            Err(e) => self.console.error(format!("Import Package: {e}")),
        }
    }

    fn package_windows(&mut self, ctx: &egui::Context) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        let exported = self.pkg_export.ui(ctx, &self.db);
        self.package_action(exported);
        // The open scene, when it has changes not saved: a package replacing it asks first.
        let unsaved = self
            .scene_path
            .as_ref()
            .filter(|_| self.dirty())
            .and_then(|p| p.strip_prefix(root.join("Assets")).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"));
        if let Some(w) = &mut self.pkg_import
            && let Some(done) = w.ui(ctx, &root, unsaved.as_deref())
        {
            self.pkg_import = None;
            self.package_action(done);
        }
    }

    fn package_action(&mut self, action: Option<crate::packages::PkgAction>) {
        use crate::packages::PkgAction;
        match action {
            Some(PkgAction::Imported {
                name,
                settings,
                written,
            }) => {
                self.refresh_assets();
                // What `umbara.toml` names may have been replaced (and refer to the package's
                // assets now).
                if let Some(project) = &mut self.project
                    && let Ok(on_disk) = crate::project::Project::open(&project.root)
                {
                    project.build = on_disk.build;
                    project.input_system = on_disk.input_system;
                    project.tags_and_layers = on_disk.tags_and_layers;
                    project.settings = on_disk.settings;
                }
                if let Some(settings) = settings
                    && let Some(project) = &mut self.project
                {
                    let db = &self.db;
                    match project.apply_package_settings(&settings, &|g| db.get(g).is_some()) {
                        Ok(notes) => {
                            for n in notes {
                                self.console.warn(format!("Project settings: {n}"));
                            }
                        }
                        Err(e) => self.console.error(e),
                    }
                }
                // The open scene, written over: shown as the package has it.
                let assets = self.db.root().to_owned();
                if let Some(open) = self.scene_path.clone()
                    && written.iter().any(|w| assets.join(w) == open)
                {
                    self.load_scene(&open);
                }
                self.console.info(format!("Imported package {name}"));
                self.open_packages_tab();
                self.pkg_manager.selected = Some(name);
            }
            Some(PkgAction::Ping(rel)) => {
                let path = self.db.root().join(rel);
                self.browser.ping(&path);
                self.bottom = Bottom::Project;
                self.show_area(Area::Bottom);
            }
            Some(PkgAction::Removed) => self.refresh_assets(),
            Some(PkgAction::Info(text)) => self.console.info(text),
            Some(PkgAction::Error(e)) => self.console.error(e),
            None => {}
        }
    }

    /// The PKG Manager tab's page.
    fn pkg_manager_ui(&mut self, ui: &mut Ui) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else {
            return;
        };
        let selected = self.browser.selection().len();
        let (action, request) = self.pkg_manager.ui(ui, &self.db, &root, selected);
        self.package_action(action);
        match request {
            Some(crate::packages::ManagerRequest::Import) => self.import_package(),
            Some(crate::packages::ManagerRequest::Export) => {
                let picked = self.browser.selection();
                self.export_package(&picked);
            }
            None => {}
        }
    }

    fn open_bottom_tab(&mut self, tab: Bottom) {
        match tab {
            Bottom::Profiler => self.profiler_tab = true,
            Bottom::Animation => self.animation_tab = true,
            Bottom::Project | Bottom::Console => {}
        }
        self.bottom = tab;
        self.show_area(Area::Bottom);
    }

    /// The Lighting tab: the open scene's sky, ambient light, reflections and fog. Its edits
    /// are undone like the scene's (they're the scene's settings).
    fn lighting_panel(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        if self.playing.is_none() && !self.timeline.previewing() {
            self.history.touch_settings(&self.scene);
        }
        let lightmap_guid = self.scene.settings.lightmaps.data.guid().to_owned();
        let lightmap_line = self.bake_line(crate::bake_state::BakeKind::Lightmaps, &lightmap_guid);
        let tags = self.tags_and_layers();
        let light_layers = self.light_layer_names();
        let mut ictx = inspector::Context {
            db: &self.db,
            cache: &mut self.cache,
            scripts: &mut self.script_fields,
            clipboard: &mut self.component_clipboard,
            tags: &tags,
            light_layers: light_layers.clone(),
            entities: Default::default(),
            gpu: None,
            pending: None,
            file_edits: Vec::new(),
            mixed: Vec::new(),
            prefix: String::new(),
            events: Default::default(),
            view_camera: None,
            euler_edits: Vec::new(),
        };
        let mut bake = false;
        let mut bake_light = false;
        let mut bake_maps = false;
        let lights = lights_summary(&self.scene);
        let lighting = &mut self.scene.settings.lighting;
        let lightmaps = &mut self.scene.settings.lightmaps;
        let realtime_gi = &mut self.scene.settings.realtime_gi;
        let light_probes = &mut self.scene.settings.light_probes;
        inspector::tab_page(
            ui,
            "lighting-tab",
            "The scene's sky, the ambient light it gives, its reflections and fog. Saved with \
             the scene.",
            |ui| {
                inspector::tab_section(ui, "Environment", "sun", |ui| {
                    inspector::settings_ui(
                        ui,
                        lighting,
                        egui::Id::new("scene-lighting"),
                        &mut ictx,
                    );
                });
                inspector::tab_section(ui, "Lights", "lightbulb", |ui| {
                    for (label, value, tip) in &lights {
                        inspector::row(ui, label, false, *tip, |ui| {
                            ui.label(RichText::new(value).color(t.text));
                        });
                    }
                });
                inspector::tab_section(ui, "Reflection Probes", "globe", |ui| {
                    ui.label(
                        RichText::new(
                            "Reflection probes capture what surrounds them for shiny surfaces \
                             nearby. Bake them again after the scene changes.",
                        )
                        .size(11.5)
                        .color(t.text_faint),
                    );
                    ui.add_space(6.0);
                    bake = ui
                        .add_sized(
                            vec2(ui.available_width(), 26.0),
                            egui::Button::new("Bake Reflection Probes"),
                        )
                        .clicked();
                });
                inspector::tab_section(ui, "Realtime Global Illumination", "sparkles", |ui| {
                    ui.label(
                        RichText::new(
                            "Light bouncing round the scene, every frame: a grid of probes over \
                             it traced on the GPU (Probes), or rays from every pixel (Per Pixel), \
                             lights every pixel of what isn't lightmapped. It follows the sun, \
                             lights and what moves (opaque, not skinned).",
                        )
                        .size(11.5)
                        .color(t.text_faint),
                    );
                    ui.add_space(4.0);
                    // On or off (settings have no title bar to hold it, as components do).
                    inspector::row(
                        ui,
                        "Enabled",
                        false,
                        Some("Traced every frame, lighting every pixel"),
                        |ui| {
                            let h = ui.spacing().interact_size.y;
                            widgets::checkbox(ui, &mut realtime_gi.enabled, h);
                        },
                    );
                    inspector::settings_ui(
                        ui,
                        realtime_gi,
                        egui::Id::new("scene-realtime-gi"),
                        &mut ictx,
                    );
                });
                inspector::tab_section(ui, "Lightmaps", "sun", |ui| {
                    ui.label(
                        RichText::new(
                            "What's marked Static > Lightmap gets the light that bounced round \
                             the scene baked onto its surfaces (lights' own light stays real \
                             time). Bake again after the scene changes.",
                        )
                        .size(11.5)
                        .color(t.text_faint),
                    );
                    ui.add_space(4.0);
                    inspector::settings_ui(
                        ui,
                        lightmaps,
                        egui::Id::new("scene-lightmaps"),
                        &mut ictx,
                    );
                    ui.add_space(6.0);
                    bake_maps = ui
                        .add_sized(
                            vec2(ui.available_width(), 26.0),
                            egui::Button::new("Bake Lightmaps"),
                        )
                        .clicked();
                    crate::bake_state::line_ui(ui, &lightmap_line);
                });
                inspector::tab_section(ui, "Light Probes", "grid-3x3", |ui| {
                    ui.label(
                        RichText::new(
                            "Light probe groups catch the light bouncing round them: what's \
                             inside takes its ambient light from them. Bake them again after \
                             the scene changes.",
                        )
                        .size(11.5)
                        .color(t.text_faint),
                    );
                    ui.add_space(4.0);
                    inspector::settings_ui(
                        ui,
                        light_probes,
                        egui::Id::new("scene-light-probes"),
                        &mut ictx,
                    );
                    ui.add_space(6.0);
                    bake_light = ui
                        .add_sized(
                            vec2(ui.available_width(), 26.0),
                            egui::Button::new("Bake Light Probes"),
                        )
                        .clicked();
                });
            },
        );
        for (path, before) in std::mem::take(&mut ictx.file_edits) {
            self.history.touch_file_bytes(&path, before);
        }
        if bake {
            self.bake_probes();
        }
        if bake_light {
            self.bake_light_probes();
        }
        if bake_maps {
            match self.bake_lightmaps() {
                Err(e) => {
                    self.console.error(e);
                    self.bottom = Bottom::Console;
                }
                Ok(_) => {
                    let guid = self.scene.settings.lightmaps.data.guid().to_owned();
                    self.bakes
                        .baked(crate::bake_state::BakeKind::Lightmaps, &guid, &self.scene);
                }
            }
        }
    }
}

/// The scene's lights and probes, counted for the Lighting tab: label, value, tooltip.
fn lights_summary(scene: &Scene) -> Vec<(&'static str, String, Option<&'static str>)> {
    use umbara_scene::components::{Light, LightKind, ProbeMode, ReflectionProbe, ShadowType};
    let (mut dir, mut point, mut spot, mut area, mut shadows) = (0, 0, 0, 0, 0);
    for e in scene.active_with::<Light>() {
        let Some(l) = scene.get::<Light>(e).filter(|l| l.enabled) else {
            continue;
        };
        match l.kind {
            LightKind::Directional => dir += 1,
            LightKind::Point => point += 1,
            LightKind::Spot | LightKind::Pyramid => spot += 1,
            LightKind::Area | LightKind::Disc | LightKind::Tube | LightKind::Box => area += 1,
        }
        shadows += usize::from(l.shadows != ShadowType::None);
    }
    let (mut baked, mut realtime, mut unbaked) = (0, 0, 0);
    for e in scene.active_with::<ReflectionProbe>() {
        let Some(p) = scene.get::<ReflectionProbe>(e).filter(|p| p.enabled) else {
            continue;
        };
        match p.mode {
            ProbeMode::Realtime => realtime += 1,
            ProbeMode::Baked if p.baked.is_none() => unbaked += 1,
            ProbeMode::Baked => baked += 1,
        }
    }
    let probes = if unbaked > 0 {
        format!("{baked} baked, {realtime} realtime, {unbaked} not baked yet")
    } else {
        format!("{baked} baked, {realtime} realtime")
    };
    let (mut groups, mut light_probes, mut stale) = (0, 0, 0);
    for e in scene.active_with::<umbara_scene::components::LightProbeGroup>() {
        let Some(g) = scene
            .get::<umbara_scene::components::LightProbeGroup>(e)
            .filter(|g| g.enabled)
        else {
            continue;
        };
        groups += 1;
        light_probes += g.grid().iter().product::<u32>();
        stale +=
            usize::from(g.mode == umbara_scene::components::LightProbeMode::Baked && !g.is_baked());
    }
    let light = match (groups, stale) {
        (0, _) => "none".to_owned(),
        (_, 0) => format!(
            "{light_probes} in {groups} group{}",
            if groups == 1 { "" } else { "s" }
        ),
        _ => format!(
            "{light_probes} in {groups} group{}, {stale} not baked yet",
            if groups == 1 { "" } else { "s" }
        ),
    };
    vec![
        (
            "Directional",
            dir.to_string(),
            Some("The first is the sun: the procedural sky follows it"),
        ),
        ("Point", point.to_string(), None),
        (
            "Spot",
            spot.to_string(),
            Some("Cones and pyramids of light"),
        ),
        (
            "Area",
            area.to_string(),
            Some("Rectangles, discs, tubes and boxes of light"),
        ),
        (
            "Casting Shadows",
            shadows.to_string(),
            Some("Each point light's shadows cost six views; a spot or area light's, one"),
        ),
        ("Reflection Probes", probes, None),
        (
            "Light Probes",
            light,
            Some("Baked groups light what's inside them (Entity > Light > Light Probe Group)"),
        ),
    ]
}

impl App {
    /// Each selected mesh becomes an LOD group: its mesh as LOD 0 and two simplified levels
    /// as its first children.
    fn generate_lods(&mut self) {
        use umbara_scene::components::LodGroup;
        let mut made = 0;
        for e in self.selection.as_slice().to_vec() {
            let Some(mr) = self.scene.get::<MeshRenderer>(e) else {
                continue;
            };
            if self.scene.get::<LodGroup>(e).is_some() {
                continue;
            }
            self.history.touch_tree(&self.scene, e);
            let base = mr.mesh.0.split('@').next().unwrap_or_default().to_owned();
            let _ = self.scene.world_mut().remove_one::<MeshRenderer>(e);
            self.scene.insert(e, LodGroup::default());
            let name = self.scene.name(e);
            for level in 0..3u32 {
                let child = self.scene.spawn(&format!("{name} LOD{level}"), Some(e));
                let mesh = if level == 0 {
                    base.clone()
                } else {
                    format!("{base}@{level}")
                };
                self.scene.insert(
                    child,
                    MeshRenderer {
                        mesh: MeshRef::new(mesh),
                        ..mr.clone()
                    },
                );
                if let Some(children) = self.scene.children(e).iter().position(|&c| c == child)
                    && children != level as usize
                {
                    self.scene.set_parent(child, Some(e), Some(level as usize));
                }
                self.history.created(&self.scene, child);
            }
            made += 1;
        }
        if made > 0 {
            self.history.label("Generate LODs");
        }
    }

    /// Bakes every enabled reflection probe of the scene into a `.uprobe` beside the scene
    /// file (in "<scene> Probes/"), and points the probe at it.
    fn bake_probes(&mut self) {
        use umbara_scene::components::{ProbeRef, ReflectionProbe};
        if self.refuse_in_play(PLAYING_BAKE) {
            return;
        }
        if self.cache.import_progress().is_some() {
            self.console
                .warn("Assets are still importing: bake the reflection probes once they're done");
            self.bottom = Bottom::Console;
            return;
        }
        let Some(scene_path) = self.scene_path.clone() else {
            self.console
                .error("Save the scene before baking its reflection probes");
            return;
        };
        let probes: Vec<Entity> = self
            .scene
            .walk()
            .into_iter()
            .filter(|&e| {
                self.scene
                    .get::<ReflectionProbe>(e)
                    .is_some_and(|p| p.enabled)
                    && self.scene.active_in_hierarchy(e)
            })
            .collect();
        if probes.is_empty() {
            self.console
                .info("The scene has no reflection probes (Entity > Light > Reflection Probe)");
            return;
        }
        let stem = scene_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dir = scene_path.with_file_name(format!("{stem} Probes"));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.console.error(format!("{}: {e}", dir.display()));
            return;
        }
        let graphics = self.graphics_settings();
        let mut assets = Assets {
            db: &self.db,
            cache: &mut self.cache,
            graphics: &graphics,
        };
        let (template, items) = viewport::bake_view(&self.scene, &mut assets);
        // Those baked from a panorama: their images.
        let panoramas: HashMap<Entity, Arc<umbara_assets::ImageData>> = probes
            .iter()
            .filter_map(|&e| {
                let p = self.scene.get::<ReflectionProbe>(e)?;
                if p.image.0.is_empty() {
                    return None;
                }
                Some((e, self.cache.image(&self.db, &p.image.0)?))
            })
            .collect();
        let Some(gpu) = self.gpu.as_mut() else {
            self.console.error("Baking needs the GPU");
            return;
        };
        let mut written = Vec::new();
        for &e in &probes {
            let center = self.scene.global_matrix(e).transform_point3(Vec3::ZERO);
            let Some(p) = self.scene.get::<ReflectionProbe>(e) else {
                continue;
            };
            let baked = match panoramas.get(&e) {
                Some(panorama) => gpu.bake_probe_from_panorama(panorama),
                None if p.image.0.is_empty() => {
                    gpu.bake_probe(&template, &items, center, p.culling_mask)
                }
                None => {
                    self.console
                        .error(format!("{}: its image can't be read", self.scene.name(e)));
                    continue;
                }
            };
            let Some(image) = baked else {
                self.console.error(format!(
                    "{}: the probe couldn't be read back",
                    self.scene.name(e)
                ));
                continue;
            };
            let path = dir.join(format!("Probe {}.uprobe", self.scene.id(e).0));
            match umbara_assets::write_atomic(&path, image.to_bytes()) {
                Ok(()) => written.push((e, path)),
                Err(err) => self.console.error(format!("{}: {err}", path.display())),
            }
        }
        self.refresh_assets();
        for (e, path) in &written {
            let Some(guid) = self.db.guid(path).map(str::to_owned) else {
                continue;
            };
            self.cache.invalidate(std::slice::from_ref(&guid));
            if let Some(mut p) = self.scene.get::<ReflectionProbe>(*e) {
                self.history.touch(&self.scene, *e);
                p.baked = ProbeRef::new(guid);
                self.scene.insert(*e, p);
            }
        }
        self.history.label("Bake Reflection Probes");
        let n = written.len();
        self.console.info(format!(
            "Baked {n} reflection probe{}",
            if n == 1 { "" } else { "s" }
        ));
    }

    /// Bakes the lightmaps of what's marked Static > Lightmap into "<scene> Lightmap.ulmap"
    /// beside the scene: each object's place in the image (as big as its surface at the
    /// density, smaller if they don't all fit), then the light that bounced onto it, traced
    /// on the GPU.
    pub fn bake_lightmaps(&mut self) -> Result<String, String> {
        use umbara_assets::lightmap::{self, LightmapData};
        use umbara_scene::components::{LightmapRef, MeshRenderer};
        if self.playing.is_some() {
            return Err(PLAYING_BAKE.to_owned());
        }
        if self.cache.import_progress().is_some() {
            return Err("Assets are still importing: bake once they're done".to_owned());
        }
        let Some(scene_path) = self.scene_path.clone() else {
            return Err("Save the scene before baking its lightmaps".to_owned());
        };
        let started = Instant::now();
        let settings = self.scene.settings.lightmaps.clone();
        let graphics = self.graphics_settings();
        let mut assets = Assets {
            db: &self.db,
            cache: &mut self.cache,
            graphics: &graphics,
        };
        let (template, mut items) = viewport::bake_view(&self.scene, &mut assets);
        for it in &mut items {
            it.lightmap = None;
        }
        // What's lightmapped: its item, its mesh unwrapped, and its surface's area.
        let mut chosen = Vec::new();
        for e in self.scene.walk() {
            if !self.scene.statics(e).lightmap
                || !self.scene.active_in_hierarchy(e)
                || !self.scene.get::<MeshRenderer>(e).is_some_and(|m| m.enabled)
            {
                continue;
            }
            let id = umbara_runtime::frame::entity_id(e);
            let Some(it) = items.iter().find(|i| i.id == id && i.skin.is_none()) else {
                continue;
            };
            let mut it = it.clone();
            if !lightmap::has_lightmap_uvs(&it.mesh) {
                it.mesh = std::sync::Arc::new(lightmap::unwrap(&it.mesh));
                it.mesh_key = format!("{}@lightmap", it.mesh_key).into();
            }
            let world = |i: u32| {
                it.model
                    .transform_point3(Vec3::from(it.mesh.positions[i as usize]))
            };
            let area: f32 = it
                .mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .filter(|t| t.iter().all(|&i| (i as usize) < it.mesh.positions.len()))
                .map(|t| {
                    (world(t[1]) - world(t[0]))
                        .cross(world(t[2]) - world(t[0]))
                        .length()
                        * 0.5
                })
                .sum();
            chosen.push((self.scene.id(e), it, area));
        }
        if chosen.is_empty() {
            return Err(
                "Nothing is marked Static > Lightmap (in the Inspector, next to the name)"
                    .to_owned(),
            );
        }
        let max = settings.max_size.clamp(64, 8192);
        let mut density = settings.texels_per_meter.max(0.01);
        let (sizes, (at, size)) = loop {
            let sizes: Vec<u32> = chosen
                .iter()
                .map(|(_, _, a)| ((a.sqrt() * density).ceil() as u32).clamp(8, max / 2))
                .collect();
            if let Some(p) = lightmap::pack(&sizes, max, 2) {
                break (sizes, p);
            }
            density *= 0.8;
            if density < 1e-3 {
                return Err("The lightmapped objects don't fit, however small".to_owned());
            }
        };
        let (w, h) = (size[0] as f32, size[1] as f32);
        let rects: Vec<[f32; 4]> = sizes
            .iter()
            .zip(&at)
            .map(|(s, p)| {
                let s = *s as f32;
                [s / w, s / h, p[0] as f32 / w, p[1] as f32 / h]
            })
            .collect();
        let targets: Vec<umbara_render::lightmap::LightmapTarget> = chosen
            .iter()
            .zip(&rects)
            .map(|((_, it, _), r)| umbara_render::lightmap::LightmapTarget {
                item: it.clone(),
                rect: *r,
            })
            .collect();
        let Some(gpu) = self.gpu.as_mut() else {
            return Err("Baking needs the GPU".to_owned());
        };
        let Some(mut pixels) = gpu.bake_lightmap(
            &template,
            &items,
            &targets,
            size,
            settings.samples.clamp(1, 65_536),
            settings.bounces.min(16),
        ) else {
            return Err(format!(
                "The GPU couldn't bake a {}x{} lightmap: try a smaller resolution",
                size[0], size[1]
            ));
        };
        umbara_render::lightmap::dilate(&mut pixels, size, 4);
        let data = LightmapData {
            width: size[0],
            height: size[1],
            objects: chosen
                .iter()
                .zip(&rects)
                .map(|((id, _, _), r)| (id.0, *r))
                .collect(),
            pixels: umbara_render::lightmap::to_half(&pixels),
        };
        let stem = scene_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file = scene_path.with_file_name(format!("{stem} Lightmap.ulmap"));
        umbara_assets::write_atomic(&file, data.to_bytes())
            .map_err(|e| format!("{}: {e}", file.display()))?;
        self.refresh_assets();
        let guid = self
            .db
            .guid(&file)
            .map(str::to_owned)
            .ok_or_else(|| format!("{}: not an asset", file.display()))?;
        self.cache.invalidate(std::slice::from_ref(&guid));
        self.history.touch_settings(&self.scene);
        // The views read it again (baked again under the same name).
        if let Some(g) = self.gpu.as_mut() {
            g.forget_lightmap();
        }
        self.scene.settings.lightmaps.data = LightmapRef::new(guid);
        self.history.label("Bake Lightmaps");
        let text = format!(
            "Baked the lightmaps of {} object{} into {} × {} texels in {:.1} s",
            chosen.len(),
            if chosen.len() == 1 { "" } else { "s" },
            size[0],
            size[1],
            started.elapsed().as_secs_f64()
        );
        self.console.info(text.clone());
        Ok(text)
    }

    /// Bakes every light probe group: each probe sees the scene as a reflection probe would,
    /// and keeps it as the light a surface facing each way gets.
    fn bake_light_probes(&mut self) {
        use umbara_scene::components::LightProbeGroup;
        if self.refuse_in_play(PLAYING_BAKE) {
            return;
        }
        if self.cache.import_progress().is_some() {
            self.console
                .warn("Assets are still importing: bake the light probes once they're done");
            self.bottom = Bottom::Console;
            return;
        }
        let groups: Vec<Entity> = self
            .scene
            .active_with::<LightProbeGroup>()
            .into_iter()
            .filter(|&e| {
                self.scene.get::<LightProbeGroup>(e).is_some_and(|g| {
                    g.enabled && g.mode == umbara_scene::components::LightProbeMode::Baked
                })
            })
            .collect();
        if groups.is_empty() {
            self.console
                .info("The scene has no light probe groups (Entity > Light > Light Probe Group)");
            return;
        }
        let started = Instant::now();
        let graphics = self.graphics_settings();
        let mut assets = Assets {
            db: &self.db,
            cache: &mut self.cache,
            graphics: &graphics,
        };
        let (template, items) = viewport::bake_view(&self.scene, &mut assets);
        let Some(gpu) = self.gpu.as_mut() else {
            self.console.error("Baking needs the GPU");
            return;
        };
        let (template, mut items) = (template, items);
        for &e in &groups {
            self.history.touch(&self.scene, e);
        }
        let probes = match umbara_runtime::frame::bake_light_probes(
            &mut self.scene,
            &groups,
            &template,
            &mut items,
            &mut |view, items, at| gpu.bake_light_probe(view, items, at),
        ) {
            Ok(n) => n,
            Err(e) => {
                self.console.error(e);
                return;
            }
        };
        self.history.label("Bake Light Probes");
        self.console.info(format!(
            "Baked {probes} light probe{} in {:.1} s",
            if probes == 1 { "" } else { "s" },
            started.elapsed().as_secs_f32()
        ));
    }

    /// Edit > Undo History: the actions that can be undone and redone; clicking one goes back
    /// (or forward) to just after it.
    fn history_ui(&mut self, ctx: &egui::Context) {
        if !self.history_window {
            return;
        }
        let t = Tokens::get(ctx);
        let mut open = true;
        let mut go: Option<isize> = None;
        egui::Window::new("Undo History")
            // In the middle of the editor, not over its panels' corner.
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .default_size(vec2(280.0, 360.0))
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!(
                        "The last {} actions are kept.",
                        self.history.limit()
                    ))
                    .size(11.5)
                    .color(t.text_faint),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let done: Vec<String> = self
                            .history
                            .undo_actions()
                            .map(|a| a.label.clone())
                            .collect();
                        let undone: Vec<String> = self
                            .history
                            .redo_actions()
                            .map(|a| a.label.clone())
                            .collect();
                        let n = done.len() as isize;
                        // Steps from now: 0 is where the scene is, -k undoes k actions.
                        let mut row = |ui: &mut Ui, label: &str, steps: isize| {
                            let current = steps == 0;
                            let color = if steps > 0 { t.text_faint } else { t.text };
                            let text = RichText::new(label).color(color);
                            if ui.selectable_label(current, text).clicked() && !current {
                                go = Some(steps);
                            }
                        };
                        row(ui, "Scene opened", -n);
                        for (i, label) in done.iter().enumerate() {
                            row(ui, label, i as isize + 1 - n);
                        }
                        for (i, label) in undone.iter().enumerate() {
                            row(ui, label, i as isize + 1);
                        }
                    });
            });
        crate::widgets::close_hover(ctx, crate::widgets::window_id("Undo History"));
        self.history_window = open;
        match go {
            Some(steps) if steps < 0 => (0..-steps).for_each(|_| self.undo()),
            Some(steps) => (0..steps).for_each(|_| self.redo()),
            None => {}
        }
    }

    fn build_ui(&mut self, ctx: &egui::Context) {
        let open_scene = self
            .scene_path
            .as_deref()
            .and_then(|p| self.db.guid(p))
            .map(str::to_owned);
        let Some(project) = &mut self.project else {
            return;
        };
        let building = self.build_job.as_ref().map(|j| j.progress.get());
        match self
            .build
            .ui(ctx, project, &self.db, open_scene.as_deref(), building)
        {
            Some(build_window::Request::Build { run }) => self.build_game(run),
            Some(build_window::Request::Cancel) => {
                if let Some(job) = &self.build_job {
                    job.progress
                        .cancel
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Some(build_window::Request::Reveal(dir)) => {
                if let Err(e) = open::that_detached(&dir) {
                    self.console.error(format!("{}: {e}", dir.display()));
                }
            }
            None => {}
        }
    }

    /// "Save changes to Main?" before something would lose them.
    fn unsaved_ui(&mut self, ctx: &egui::Context) {
        let Some(pending) = self.pending.clone() else {
            return;
        };
        let t = Tokens::get(ctx);
        let mut answer = None;
        egui::Modal::new(egui::Id::new("unsaved"))
            .frame(theme::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(400.0);
                ui.label(
                    RichText::new(format!("Save changes to {}?", self.scene.name))
                        .font(theme::semibold(15.0)),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("They will be lost if you don't save them.").color(t.text_dim),
                );
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Save").color(t.accent_text))
                                .fill(t.accent)
                                .min_size(vec2(90.0, 26.0)),
                        )
                        .clicked()
                    {
                        answer = Some(0);
                    }
                    if ui
                        .add(egui::Button::new("Don't Save").min_size(vec2(90.0, 26.0)))
                        .clicked()
                    {
                        answer = Some(1);
                    }
                    if ui
                        .add(egui::Button::new("Cancel").min_size(vec2(90.0, 26.0)))
                        .clicked()
                    {
                        answer = Some(2);
                    }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    answer = Some(2);
                }
            });
        match answer {
            Some(0) => {
                self.pending = None;
                self.stop();
                if self.save_scene() {
                    self.run(pending);
                }
            }
            Some(1) => {
                self.pending = None;
                self.stop();
                // Unsaved edits are dropped: what's on disk is what counts.
                self.saved_version = self.history.version();
                self.run(pending);
            }
            Some(_) => self.pending = None,
            None => {}
        }
    }

    fn new_project_ui(&mut self, ctx: &egui::Context) {
        let Some(np) = self.new_project.as_mut() else {
            return;
        };
        let t = Tokens::get(ctx);
        let mut close = false;
        let mut create = false;
        egui::Modal::new(egui::Id::new("new-project"))
            .frame(theme::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.label(RichText::new("New Project").font(theme::semibold(16.0)));
                ui.add_space(10.0);
                egui::Grid::new("new-project-grid")
                    .num_columns(2)
                    .spacing(vec2(12.0, 8.0))
                    .show(ui, |ui| {
                        ui.label("Name");
                        let name = ui.add(widgets::text_field(&mut np.name).desired_width(340.0));
                        if !np.focused {
                            np.focused = true;
                            name.request_focus();
                            // All of the suggested name selected: typing replaces it.
                            let id = name.id;
                            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                                let all = egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(np.name.chars().count()),
                                );
                                state.cursor.set_char_range(Some(all));
                                state.store(ui.ctx(), id);
                            }
                        }
                        if name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            create = true;
                        }
                        ui.end_row();
                        ui.label("Location");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(np.location.display().to_string())
                                        .color(t.text_dim),
                                )
                                .truncate(),
                            );
                        });
                        ui.end_row();
                        ui.label("");
                        if ui.button("Browse…").clicked()
                            && let Some(dir) = rfd::FileDialog::new()
                                // (Umbara Projects may not exist yet: the folder it would be in.)
                                .set_directory(
                                    np.location
                                        .ancestors()
                                        .find(|d| d.is_dir())
                                        .unwrap_or(&np.location),
                                )
                                .pick_folder()
                        {
                            np.location = dir;
                        }
                        ui.end_row();
                    });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "Creates {}",
                        np.location.join(np.name.trim()).display()
                    ))
                    .size(11.5)
                    .color(t.text_faint),
                );
                if let Some(e) = &np.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e).color(t.danger));
                }
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Create").color(t.accent_text))
                                .fill(t.accent)
                                .min_size(vec2(90.0, 26.0)),
                        )
                        .clicked()
                    {
                        create = true;
                    }
                    if ui
                        .add(egui::Button::new("Cancel").min_size(vec2(90.0, 26.0)))
                        .clicked()
                    {
                        close = true;
                    }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        if create {
            match Project::create(&np.location, &np.name) {
                Ok(project) => {
                    let root = project.root.clone();
                    self.new_project = None;
                    self.guard(Pending::OpenProject(root));
                    return;
                }
                Err(e) => np.error = Some(e),
            }
        }
        if close {
            self.new_project = None;
        }
    }

    fn about_ui(&mut self, ctx: &egui::Context) {
        if !self.about {
            return;
        }
        let t = Tokens::get(ctx);
        let resp = egui::Modal::new(egui::Id::new("about"))
            .frame(theme::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.vertical_centered(|ui| {
                    ui.add(
                        egui::Image::new(egui::include_image!("../assets/app-icon/umbara.svg"))
                            .fit_to_exact_size(vec2(72.0, 72.0)),
                    );
                    ui.add_space(6.0);
                    ui.label(RichText::new("Umbara").font(theme::semibold(20.0)));
                    ui.label(
                        RichText::new(format!("Version {}", env!("CARGO_PKG_VERSION")))
                            .color(t.text_dim),
                    );
                    ui.label(RichText::new("Iván Serrano Martín").color(t.text));
                    ui.add_space(4.0);
                    ui.label(RichText::new(&self.gpu_name).size(11.5).color(t.text_faint));
                    ui.add_space(10.0);
                });
                // Who Umbara is built on.
                egui::Frame::new()
                    .fill(t.field)
                    .corner_radius(t.radius)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(200.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (title, list) in [
                                    ("Includes", crate::credits::INCLUDED),
                                    ("Built with", crate::credits::LIBRARIES),
                                ] {
                                    ui.label(RichText::new(title).font(theme::semibold(12.0)));
                                    ui.add_space(2.0);
                                    for c in list {
                                        ui.label(RichText::new(c.what).size(12.0).color(t.text));
                                        ui.label(
                                            RichText::new(format!("{} · {}", c.by, c.licence))
                                                .size(11.0)
                                                .color(t.text_faint),
                                        );
                                        ui.add_space(3.0);
                                    }
                                    ui.add_space(6.0);
                                }
                            });
                    });
                ui.add_space(10.0);
                ui.vertical_centered(|ui| {
                    if ui.button("Close").clicked() {
                        self.about = false;
                    }
                });
            });
        if resp.should_close() {
            self.about = false;
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match &self.project {
            Some(p) => format!(
                "{}{} - {} - {}",
                self.scene.name,
                if self.dirty() { "*" } else { "" },
                p.name,
                crate::project::editor_title()
            ),
            None => crate::project::editor_title(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Housekeeping once a frame: closing, focus, the asset scan.
    fn housekeeping(&mut self, ctx: &egui::Context) {
        let _s = umbara_assets::profile::scope("Editor: Housekeeping");
        // Unsaved changes: ask before the window closes.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Quit);
        }
        if self.quitting {
            self.quitting = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Back from another program: files may have changed.
        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused {
            self.refresh_assets();
        } else if self.asset_watch.as_ref().is_some_and(|w| w.take_changed()) {
            // Files changed (the watching thread saw it): the Project panel's folders are read
            // again only if assets did.
            self.refresh_assets_now(false);
        }
        self.was_focused = focused;
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // The Profiler: the frame since the last one, while it's shown (and asks for frames
        // to keep coming).
        let shown =
            (self.bottom == Bottom::Profiler || self.fps_check.is_some()) && self.project.is_some();
        let gpu = self.gpu.as_ref();
        self.profiler
            .tick(shown, || gpu.map(|g| g.timings()).unwrap_or_default());
        if shown && self.profiler.recording {
            ctx.request_repaint();
        }
        self.pace_frames();
        self.fps_check(&ctx);
        // What background imports finished: drawn from this frame on.
        if self.cache.poll() {
            ctx.request_repaint();
        }
        for w in self.cache.take_warnings() {
            self.console.warn(w);
        }
        if self.cache.import_progress().is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.advance_loading(&ctx);
        // What agents connected to the editor ask, between frames.
        self.serve_agents(&ctx);
        self.open_pending_package();
        self.poll_update();
        // eframe shows the window after the first frame; maximize it on the next one.
        if MAXIMIZE_WHEN_SHOWN.load(Ordering::Relaxed) {
            if ctx.cumulative_frame_nr() >= 1 {
                MAXIMIZE_WHEN_SHOWN.store(false, Ordering::Relaxed);
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            } else {
                ctx.request_repaint();
            }
        }
        self.update_title(&ctx);
        if self.project.is_none() {
            let t = Tokens::get(&ctx);
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(t.dock))
                .show(ui, |ui| self.home(ui));
            self.new_project_ui(&ctx);
            self.loading_window(&ctx);
            return;
        }
        self.housekeeping(&ctx);
        self.watch();
        self.prefs.keymap().publish(&ctx);
        self.scene_view.look_sensitivity = self.prefs.look_sensitivity;
        self.scene_view.zoom_speed = self.prefs.zoom_speed;
        self.scene_view.smaa =
            self.prefs.scene_anti_aliasing == crate::preferences::SceneAntiAliasing::Smaa;
        umbara_assets::blender::set_path(Some(self.prefs.blender_path.trim().into()));
        // Nothing is done with the keys while something opens, nor behind a dialog, nor
        // while Preferences records them for a shortcut.
        if self.loading.is_none() && !modal_open(&ctx) && !self.prefs_window.recording() {
            self.shortcuts(&ctx);
        }
        self.poll_build(&ctx);
        self.poll_bakes(&ctx);
        self.quick_open(&ctx);
        self.references_ui(&ctx);
        self.follow_game_focus(&ctx);
        // In Play, the scripts' fields: edited in the Inspector, to the game; changed by the
        // game, to the Inspector.
        self.push_script_fields();
        self.run_game(&ctx);
        self.answer_agents_after_frame();
        self.pull_script_fields();
        self.watch_play(&ctx);
        // Outside Play, particle systems run too: effects show as they're made.
        if self.playing.is_none() {
            let dt = ctx.input(|i| i.stable_dt).min(0.1);
            let gravity = self.physics_settings().gravity;
            umbara_scene::particles::step_all(&mut self.scene, dt, gravity);
            // Frames keep coming while a system shows something moving (in the Scene or
            // Game view, whichever is in front), not for those stopped or switched off.
            let shown = matches!(self.center, Center::Scene | Center::Game)
                && self.maximized.is_none_or(|a| a == Area::Center);
            if shown && particles_moving(&self.scene) {
                ctx.request_repaint();
            }
        }
        self.apply_game_cursor(&ctx);
        self.selection.retain_alive(&self.scene);
        let t = Tokens::get(&ctx);
        // The editor is tinted while the game runs, so edits that will be lost stand out.
        let chrome = if self.playing.is_none() {
            t.chrome
        } else {
            t.play_tint
        };

        egui::Panel::top("menu")
            .frame(
                egui::Frame::new()
                    .fill(chrome)
                    .inner_margin(egui::Margin::symmetric(2, 0)),
            )
            // A line between the menus and the rest of the window.
            .show_separator_line(true)
            .show(ui, |ui| self.menu_bar(ui));
        // The play controls with a little room above and below.
        egui::Panel::top("toolbar")
            .exact_size(widgets::TOOL_GROUP_H + 8.0)
            .frame(egui::Frame::new().fill(chrome))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status")
            .exact_size(24.0)
            .frame(egui::Frame::new().fill(t.status_bar))
            .show_separator_line(false)
            .show(ui, |ui| self.status_bar(ui));
        // The area clicked last gets keys like F2 and Del.
        if ctx.input(|i| i.pointer.any_pressed())
            && let Some(p) = ctx.pointer_interact_pos()
            && let Some((area, _)) = self.areas.iter().find(|(_, r)| r.contains(p))
        {
            self.focus = *area;
        }
        self.areas.clear();
        if let Some(area) = self.maximized {
            let r = egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(match area {
                    Area::Center => t.dock,
                    _ => t.panel,
                }))
                .show(ui, |ui| {
                    widgets::fill(ui);
                    match area {
                        Area::Hierarchy => self.hierarchy_panel(ui),
                        Area::Center => self.center_panel(ui),
                        Area::Inspector => self.inspector_panel(ui),
                        Area::Bottom => self.bottom_panel(ui),
                    }
                });
            self.areas.push((area, r.response.rect));
        } else {
            // (A new id when its default changed, so a width saved by an older editor doesn't
            // hide it; resized by the user, it's remembered as before.)
            let r = egui::Panel::right("inspector-panel")
                .resizable(true)
                .default_size(INSPECTOR_W)
                .size_range(240.0..=900.0)
                .frame(egui::Frame::new().fill(t.panel))
                .show(ui, |ui| {
                    widgets::fill(ui);
                    self.inspector_panel(ui);
                });
            self.areas.push((Area::Inspector, r.response.rect));
            let r = egui::Panel::bottom("project")
                .resizable(true)
                .default_size(250.0)
                .size_range(120.0..=700.0)
                .frame(egui::Frame::new().fill(t.panel))
                .show(ui, |ui| {
                    widgets::fill(ui);
                    self.bottom_panel(ui);
                });
            self.areas.push((Area::Bottom, r.response.rect));
            let r = egui::Panel::left("hierarchy")
                .resizable(true)
                .default_size(HIERARCHY_W)
                .size_range(180.0..=600.0)
                .frame(egui::Frame::new().fill(t.panel))
                .show(ui, |ui| {
                    widgets::fill(ui);
                    self.hierarchy_panel(ui);
                });
            self.hierarchy_w = r.response.rect.width();
            self.areas.push((Area::Hierarchy, r.response.rect));
            let r = egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(t.dock))
                .show(ui, |ui| self.center_panel(ui));
            self.areas.push((Area::Center, r.response.rect));
        }

        // A newly picked entity is shown in the Hierarchy: its parents opened, scrolled to.
        let primary = self.selection.primary();
        if primary != self.revealed {
            if let Some(e) = primary {
                self.hierarchy.reveal(&self.scene, e);
                self.hierarchy.scroll_to(e);
            }
            self.revealed = primary;
        }
        // The asset chooser's thumbnails: those it lacks made (as the Project panel's), and
        // the ones there are shared with it.
        let mut wanted: Vec<PathBuf> = ctx
            .data_mut(|d| d.remove_temp(crate::asset_chooser::wanted_id()))
            .unwrap_or_default();
        if !wanted.is_empty() {
            // A model's parts all ask for its one picture.
            wanted.sort();
            wanted.dedup();
            self.browser.wanted.extend(wanted);
            self.update_thumbnails(&ctx);
            let thumbs = std::sync::Arc::new(self.browser.thumbs.clone());
            ctx.data_mut(|d| d.insert_temp(crate::asset_chooser::thumbs_id(), thumbs));
        }
        // The terrains' data, for their Inspector and brushes (and colliders and scripts).
        if self.project.is_some() {
            umbara_runtime::terrain::ensure(&self.scene, &self.db);
        }
        self.record(&ctx);
        self.history_ui(&ctx);
        self.build_ui(&ctx);
        self.impostor_ui(&ctx);
        self.package_windows(&ctx);
        self.occlusion_preview();
        self.project_settings_ui(&ctx);
        let theme_before = self.theme;
        let font_before = self.prefs.font;
        let mut theme_kind = self.theme;
        let prefs_changed = self.prefs_window.ui(&ctx, &mut self.prefs, &mut theme_kind);
        if std::mem::take(&mut self.prefs_window.reset_layout) {
            self.reset_layout(&ctx);
        }
        if prefs_changed {
            if theme_kind != theme_before {
                self.set_theme(&ctx, theme_kind);
            }
            if self.prefs.font != font_before {
                theme::install_fonts(&ctx, self.prefs.font);
            }
            ctx.set_zoom_factor(self.prefs.interface_scale());
            // Saved with the rest of the editor's state.
            ctx.request_repaint();
        } else if (ctx.zoom_factor() - self.prefs.interface_scale()).abs() > 0.001 {
            // Ctrl + / Ctrl - zoomed the interface: remembered as the preference.
            self.prefs.ui_scale = ctx.zoom_factor();
        }
        self.input_editor_ui(&ctx);
        self.graph_editor_ui(&ctx);
        self.script_graph_ui(&ctx);
        self.unsaved_ui(&ctx);
        self.new_project_ui(&ctx);
        self.about_ui(&ctx);
        self.loading_window(&ctx);
        self.build_progress(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.remember_scene_view();
        let saved = Saved {
            theme: self.theme,
            recent: self.recent.clone(),
            camera: self.scene_view.camera,
            tool: self.tool,
            view: self.scene_view.options,
            maximize_on_play: self.maximize_on_play,
            clear_on_play: self.console.clear_on_play,
            game_aspect: self.game_aspect,
            game_stats: self.game_stats.is_some(),
            prefs: self.prefs.clone(),
            update: self.update.clone(),
        };
        eframe::set_value(storage, eframe::APP_KEY, &saved);
    }
}

/// Writes the API's types (`Library/Types/umbara.d.luau`) and, if the project has none yet,
/// VS Code settings pointing luau-lsp at them. Returns whether it wrote anything new.
pub fn write_script_project(root: &Path) -> Result<bool, String> {
    let io = |p: &Path| {
        let p = p.to_owned();
        move |e: std::io::Error| format!("{}: {e}", p.display())
    };
    let types = root.join("Library").join("Types");
    std::fs::create_dir_all(&types).map_err(io(&types))?;
    let defs = types.join("umbara.d.luau");
    let old = std::fs::read_to_string(&defs).unwrap_or_default();
    let mut wrote = false;
    if old != umbara_script::DEFINITIONS {
        umbara_assets::write_atomic(&defs, umbara_script::DEFINITIONS).map_err(io(&defs))?;
        wrote = true;
    }
    let vscode = root.join(".vscode");
    let settings = vscode.join("settings.json");
    if !settings.exists() {
        std::fs::create_dir_all(&vscode).map_err(io(&vscode))?;
        let text = r#"{
    "luau-lsp.types.definitionFiles": ["Library/Types/umbara.d.luau"],
    "luau-lsp.platform.type": "standard",
    "luau-lsp.sourcemap.enabled": false,
    "files.exclude": { "**/*.meta": true }
}
"#;
        umbara_assets::write_atomic(&settings, text).map_err(io(&settings))?;
        let ext = vscode.join("extensions.json");
        if !ext.exists() {
            umbara_assets::write_atomic(
                &ext,
                "{\n    \"recommendations\": [\"JohnnyMorganz.luau-lsp\"]\n}\n",
            )
            .map_err(io(&ext))?;
        }
        wrote = true;
    }
    // Debugging: Attach to the editor's Play mode (or a game started to be debugged).
    let launch = vscode.join("launch.json");
    if !launch.exists() {
        std::fs::create_dir_all(&vscode).map_err(io(&vscode))?;
        umbara_assets::write_atomic(&launch, LAUNCH_JSON).map_err(io(&launch))?;
        wrote = true;
    }
    Ok(wrote)
}

/// The project's `.vscode/launch.json`: attaching the debugger to the editor's port.
pub const LAUNCH_JSON: &str = r#"{
    "version": "0.2.0",
    "configurations": [
        {
            "type": "umbara",
            "request": "attach",
            "name": "Attach to Umbara",
            "port": 21110
        }
    ]
}
"#;

/// The VS Code extension the debugger's attached from (`vscode/`): its files, by their path
/// in it.
const DEBUG_EXTENSION: [(&str, &str); 3] = [
    ("package.json", include_str!("../vscode/package.json")),
    ("extension.js", include_str!("../vscode/extension.js")),
    ("README.md", include_str!("../vscode/README.md")),
];

/// The extension's id and version, as VS Code names its folder (`umbara.umbara-luau-debug-0.1.0`).
fn debug_extension_id() -> (String, String) {
    let package: serde_json::Value = serde_json::from_str(DEBUG_EXTENSION[0].1).unwrap_or_default();
    let field = |k: &str| package[k].as_str().unwrap_or_default().to_owned();
    (
        format!("{}.{}", field("publisher"), field("name")),
        field("version"),
    )
}

/// The extension packed as VS Code installs it: a `.vsix` (a zip of it under `extension/`,
/// with its manifest).
pub fn debug_extension_vsix() -> Result<Vec<u8>, String> {
    use std::io::Write as _;
    let (id, version) = debug_extension_id();
    let (publisher, name) = id.split_once('.').unwrap_or(("umbara", &id));
    let manifest = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="{name}" Version="{version}" Publisher="{publisher}"/>
    <DisplayName>Umbara Luau Debugger</DisplayName>
    <Description xml:space="preserve">Debug the Luau scripts of an Umbara game.</Description>
    <Categories>Debuggers</Categories>
    <GalleryFlags>Public</GalleryFlags>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="^1.60.0"/>
    </Properties>
  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code"/>
  </Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
  </Assets>
</PackageManifest>
"#
    );
    let types = r#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension=".json" ContentType="application/json"/><Default Extension=".js" ContentType="application/javascript"/><Default Extension=".md" ContentType="text/markdown"/><Default Extension=".vsixmanifest" ContentType="text/xml"/></Types>
"#;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let files = [
        ("extension.vsixmanifest".to_owned(), manifest.as_str()),
        ("[Content_Types].xml".to_owned(), types),
    ]
    .into_iter()
    .chain(
        DEBUG_EXTENSION
            .iter()
            .map(|(p, t)| (format!("extension/{p}"), *t)),
    );
    for (path, text) in files {
        zip.start_file(path, options).map_err(|e| e.to_string())?;
        zip.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = zip.finish().map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// Whether VS Code has this version of the debugger's extension (in the user's extensions).
fn debug_extension_installed() -> bool {
    let (id, version) = debug_extension_id();
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    home.join(".vscode")
        .join("extensions")
        .join(format!("{id}-{version}"))
        .join("package.json")
        .exists()
}

/// Installs the debugger's extension in VS Code (`code --install-extension`), from its
/// `.vsix` written in the project's Library.
fn install_debug_extension(root: &Path) -> Result<(), String> {
    let vsix = root
        .join(crate::project::LIBRARY)
        .join("umbara-luau-debug.vsix");
    umbara_assets::write_atomic(&vsix, debug_extension_vsix()?)
        .map_err(|e| format!("{}: {e}", vsix.display()))?;
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg("code");
        c
    } else {
        std::process::Command::new("code")
    };
    cmd.arg("--install-extension").arg(&vsix).arg("--force");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Opens `root` in VS Code (`code`), without a console window flashing on Windows.
fn open_in_vscode(root: &Path) -> std::io::Result<()> {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg("code").arg(root);
        c
    } else {
        let mut c = std::process::Command::new("code");
        c.arg(root);
        c
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW
        cmd.creation_flags(0x0800_0000);
    }
    let status = cmd.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("code failed"))
    }
}

/// Scripts from their files and prefabs from theirs, for Play mode.
/// What Quick Open found.
#[derive(Clone)]
enum Found {
    Command(Command),
    Asset(PathBuf),
    Entity(Entity),
}

/// An occlusion or navmesh bake running on a thread of its own, for the scene open when it
/// started. Dropped before it's done, it stops.
struct BakeJob {
    kind: BakeKind,
    /// `None` once joined.
    thread: Option<std::thread::JoinHandle<Baked>>,
    progress: std::sync::Arc<BakeProgress>,
    /// The project and scene it bakes: with another open, it's cancelled.
    project: Option<PathBuf>,
    scene: PathBuf,
    /// Where its file goes.
    file: PathBuf,
    /// What the scene was when it started (see [`crate::bake_state::fingerprint`]).
    print: u64,
}

/// What a bake made: its file's bytes and what it says; or why it failed.
type Baked = Result<(Vec<u8>, String), String>;

impl Drop for BakeJob {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

/// A bake's name, as its tab and the console say it.
fn bake_name(kind: BakeKind) -> &'static str {
    match kind {
        BakeKind::Lightmaps => "Lightmaps",
        BakeKind::Occlusion => "Occlusion culling",
        BakeKind::Navigation => "Navigation",
    }
}

/// A build running on a thread of its own.
struct BuildJob {
    thread: std::thread::JoinHandle<Result<umbara_runtime::export::Built, String>>,
    progress: std::sync::Arc<umbara_runtime::export::Progress>,
    /// Run the game once built.
    run: bool,
    name: String,
    platform: umbara_runtime::export::Platform,
    started: Instant,
}

/// What the system's clipboard holds of copied entities: RON (a scene file's), after a line
/// saying what it is.
const ENTITIES_TEXT: &str = "// Umbara entities\n";

fn entities_text(data: &SceneData) -> Option<String> {
    umbara_scene::data_to_ron(data)
        .ok()
        .map(|ron| format!("{ENTITIES_TEXT}{ron}"))
}

/// Entities copied as [`entities_text`]; `None` for any other text.
fn entities_of_text(text: &str) -> Option<SceneData> {
    let ron = text.replace("\r\n", "\n");
    let ron = ron.strip_prefix(ENTITIES_TEXT)?;
    ron::from_str::<SceneData>(ron)
        .ok()
        .filter(|d| !d.entities.is_empty())
}

/// What a thumbnail of the asset `guid` shows, as a number: its file's `stamp`, and a
/// material's values, its textures as they load and its shader's code.
fn thumb_version(
    cache: &mut AssetCache,
    db: &AssetDb,
    guid: &str,
    kind: AssetKind,
    stamp: u64,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    stamp.hash(&mut h);
    if kind == AssetKind::Material
        && let Some(m) = cache.material(db, guid)
    {
        format!("{m:?}").hash(&mut h);
        for t in m.textures() {
            cache.image(db, t).is_some().hash(&mut h);
        }
        if let Ok(d) = cache.shader(db, &m.shader) {
            d.code.hash(&mut h);
        }
    }
    h.finish()
}

/// Whether a particle system of the scene shows something moving: enabled, on an active
/// entity, not paused, and emitting or with particles alive.
fn particles_moving(scene: &Scene) -> bool {
    use umbara_scene::particles::{ParticleSystem, Particles};
    scene.active_with::<ParticleSystem>().into_iter().any(|e| {
        scene
            .get_ref::<ParticleSystem>(e)
            .is_some_and(|s| s.enabled)
            && scene
                .get_ref::<Particles>(e)
                .is_some_and(|p| !p.paused && (p.playing || p.alive() > 0))
    })
}

/// The window over the editor while a project or scene opens (a modal).
const LOADING_WINDOW: &str = "loading-window";

/// Whether a modal dialog (Save changes?, New Project, About, the build's progress, an asset
/// chooser) showed last frame: the keys are its, not the scene's behind it. The window shown
/// while something opens isn't counted: whether something opens is known as of this frame,
/// and the keys work again from the frame it's done.
fn modal_open(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.top_modal_layer())
        .is_some_and(|l| l.id != egui::Id::new(LOADING_WINDOW))
}

/// Commands that act on the scene's selection: held back while the keyboard is another
/// panel's (see [`App::keys_elsewhere`]).
fn scene_selection_command(c: Command) -> bool {
    matches!(
        c,
        Command::Delete
            | Command::Duplicate
            | Command::Copy
            | Command::Cut
            | Command::Paste
            | Command::PasteAsChild
            | Command::SelectAll
            | Command::Rename
            | Command::Frame
            | Command::Follow
            | Command::Hide
            | Command::Isolate
            | Command::TogglePickable
            | Command::ToggleActive
    )
}

/// What uses an asset: assets, and entities of the open scene. Before a delete, the editor asks.
struct References {
    path: PathBuf,
    assets: Vec<PathBuf>,
    entities: Vec<Entity>,
    deleting: bool,
}

/// The window and taskbar icon (the `.exe` gets the same picture from `build.rs`).
pub fn window_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/app-icon/umbara-256.png"))
        .unwrap_or_default()
}

/// With no console window, a crash would leave no trace: the panic also goes to `crash.log` in
/// the editor's data folder.
pub fn install_crash_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = eframe::storage_dir("umbara") {
            let _ = std::fs::create_dir_all(&dir);
            let text = format!("{info}\n\n{}\n", std::backtrace::Backtrace::force_capture());
            let _ = std::fs::write(dir.join("crash.log"), text);
        }
        default(info);
    }));
}

/// Project Settings > Physics: gravity, the fixed step, the solver, and the layer collision
/// matrix (named layers only, each pair once). Returns whether anything changed.
pub(crate) fn physics_settings_ui(
    ui: &mut Ui,
    p: &mut umbara_scene::settings::PhysicsSettings,
    ctx: &mut inspector::Context,
) -> bool {
    let before = p.clone();
    inspector::row(
        ui,
        "Default Material",
        false,
        Some("The physics material of colliders that name none."),
        |ui| {
            inspector::asset_picker(
                ui,
                egui::Id::new("physics-default-material"),
                &mut p.default_material.0,
                inspector::Kind::PhysicsMaterial,
                ctx,
            );
        },
    );
    ui.add_space(4.0);
    let tags = ctx.tags;
    egui::Grid::new("physics-settings")
        .num_columns(2)
        .spacing(vec2(12.0, 6.0))
        .show(ui, |ui| {
            ui.label("Gravity");
            ui.horizontal(|ui| {
                for v in [&mut p.gravity.x, &mut p.gravity.y, &mut p.gravity.z] {
                    crate::number::number(
                        ui,
                        v,
                        crate::number::NumberOpts {
                            speed: 0.05,
                            decimals: 2,
                            width: Some(70.0),
                            ..Default::default()
                        },
                    );
                }
            });
            ui.end_row();
            ui.label("Fixed Timestep")
                .on_hover_text("Seconds between physics steps (0.02: 50 a second)");
            crate::number::number(
                ui,
                &mut p.fixed_timestep,
                crate::number::NumberOpts {
                    speed: 0.001,
                    range: Some((1.0 / 240.0, 0.1)),
                    decimals: 4,
                    width: Some(80.0),
                    ..Default::default()
                },
            );
            ui.end_row();
            ui.label("Max Steps Per Frame")
                .on_hover_text("When frames are slow, physics catches up at most this many steps");
            crate::number::number(
                ui,
                &mut p.max_steps_per_frame,
                crate::number::NumberOpts {
                    speed: 0.1,
                    range: Some((1.0, 32.0)),
                    width: Some(80.0),
                    ..Default::default()
                },
            );
            ui.end_row();
            ui.label("Solver Iterations")
                .on_hover_text("More: stiffer stacks and joints, for more time");
            crate::number::number(
                ui,
                &mut p.solver_iterations,
                crate::number::NumberOpts {
                    speed: 0.1,
                    range: Some((1.0, 32.0)),
                    width: Some(80.0),
                    ..Default::default()
                },
            );
            ui.end_row();
            ui.label("Determinism").on_hover_text(
                "Local: the same input gives the same game on the same machine and build. \
                 Scripts' updates, animation and characters run in fixed steps too, and \
                 math.random starts from the same seed",
            );
            widgets::combo("physics-determinism")
                .selected_text(p.determinism.label())
                .width(240.0)
                .show_ui(ui, |ui| {
                    for d in umbara_scene::settings::Determinism::ALL {
                        ui.selectable_value(&mut p.determinism, d, d.label());
                    }
                });
            ui.end_row();
        });
    ui.add_space(10.0);
    ui.label(RichText::new("Layer Collision Matrix").font(theme::semibold(12.5)));
    let named = tags.named_layers();
    layer_matrix(ui, &named, p);
    *p != before
}

/// The layer collision matrix: a row per layer, a column per layer (named upright above it),
/// a box ticked where the two collide, each pair once. The row and column under the pointer
/// are lit, so a box is read against its names.
fn layer_matrix(
    ui: &mut Ui,
    named: &[(u8, String)],
    p: &mut umbara_scene::settings::PhysicsSettings,
) {
    let t = Tokens::get(ui.ctx());
    let n = named.len();
    if n == 0 {
        return;
    }
    const CELL: f32 = 20.0;
    let font = egui::FontId::proportional(11.5);
    let widest = named
        .iter()
        .map(|(_, name)| {
            ui.painter()
                .layout_no_wrap(name.clone(), font.clone(), t.text)
                .size()
                .x
        })
        .fold(0.0f32, f32::max);
    let names_w = (widest + 12.0).clamp(60.0, 170.0);
    let header_h = (widest + 10.0).clamp(40.0, 130.0);
    let size = vec2(names_w + n as f32 * CELL, header_h + n as f32 * CELL);
    egui::ScrollArea::both()
        .id_salt("layer-matrix")
        .max_height(380.0)
        .show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let grid = egui::Rect::from_min_max(
                egui::pos2(rect.left() + names_w, rect.top() + header_h),
                rect.max,
            );
            // The row and column under the pointer.
            let (hover_row, hover_col) = match ui.ctx().pointer_hover_pos() {
                Some(at) if grid.contains(at) => (
                    Some(((at.y - grid.top()) / CELL) as usize),
                    Some(((at.x - grid.left()) / CELL) as usize),
                ),
                _ => (None, None),
            };
            let painter = ui.painter_at(rect);
            let band = t.hover.gamma_multiply(0.6);
            if let Some(r) = hover_row {
                let y = grid.top() + r as f32 * CELL;
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(rect.left(), y),
                        egui::pos2(grid.right(), y + CELL),
                    ),
                    0.0,
                    band,
                );
            }
            if let Some(c) = hover_col {
                let x = grid.left() + c as f32 * CELL;
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x, rect.top()),
                        egui::pos2(x + CELL, grid.bottom()),
                    ),
                    0.0,
                    band,
                );
            }
            // Columns: the layers from the last to the first, named upright.
            for c in 0..n {
                let (_, name) = &named[n - 1 - c];
                let lit = hover_col == Some(c);
                let galley = painter.layout_no_wrap(
                    name.clone(),
                    font.clone(),
                    if lit { t.text } else { t.text_dim },
                );
                let x = grid.left() + c as f32 * CELL + CELL * 0.5 - galley.size().y * 0.5;
                let at = egui::pos2(x, grid.top() - 5.0);
                let clip = egui::Rect::from_min_max(
                    egui::pos2(grid.left() + c as f32 * CELL, rect.top()),
                    egui::pos2(grid.left() + (c + 1) as f32 * CELL, grid.top()),
                );
                ui.painter().with_clip_rect(clip).add(
                    egui::epaint::TextShape::new(at, galley, t.text)
                        .with_angle(-std::f32::consts::FRAC_PI_2),
                );
            }
            for (k, (a, an)) in named.iter().enumerate() {
                let y = grid.top() + k as f32 * CELL;
                let lit = hover_row == Some(k);
                painter
                    .with_clip_rect(egui::Rect::from_min_max(
                        egui::pos2(rect.left(), y),
                        egui::pos2(grid.left() - 4.0, y + CELL),
                    ))
                    .text(
                        egui::pos2(grid.left() - 8.0, y + CELL * 0.5),
                        egui::Align2::RIGHT_CENTER,
                        an,
                        font.clone(),
                        if lit { t.text } else { t.text_dim },
                    );
                for c in 0..n {
                    let j = n - 1 - c;
                    // Each pair once: the upper triangle.
                    if j < k {
                        continue;
                    }
                    let (b, bn) = &named[j];
                    let cell = egui::Rect::from_min_size(
                        egui::pos2(grid.left() + c as f32 * CELL, y),
                        vec2(CELL, CELL),
                    );
                    let mut on = p.collides(*a, *b);
                    if widgets::checkbox_at(ui, cell, &mut on)
                        .on_hover_text(format!("{an} Ã— {bn}"))
                        .changed()
                    {
                        p.set_collides(*a, *b, on);
                    }
                }
            }
        });
}

mod agents;

#[cfg(test)]
mod regressions;

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_scene::components::{Light, LightKind, ProbeMode, ReflectionProbe, ShadowType};

    /// Every key the editor gives scripts is one they're told exists (`Input.key` warns
    /// about the others).
    #[test]
    fn keys_scripts_read_are_known_names() {
        for k in egui::Key::ALL {
            let name = key_name(*k);
            assert!(umbara_script::input::is_key_name(&name), "{name}");
        }
    }

    /// The Lighting tab counts the enabled lights by kind, those casting shadows, and the
    /// probes by how they're made.
    #[test]
    fn the_lighting_tab_counts_lights_and_probes() {
        let mut scene = Scene::new("Test");
        for (kind, shadows, enabled) in [
            (LightKind::Directional, ShadowType::Soft, true),
            (LightKind::Point, ShadowType::None, true),
            (LightKind::Point, ShadowType::Hard, true),
            (LightKind::Spot, ShadowType::Soft, false),
        ] {
            let e = scene.spawn("Light", None);
            scene.insert(
                e,
                Light {
                    kind,
                    shadows,
                    enabled,
                    ..Default::default()
                },
            );
        }
        let group = scene.spawn("Light Probes", None);
        scene.insert(group, umbara_scene::components::LightProbeGroup::default());
        for mode in [ProbeMode::Realtime, ProbeMode::Baked] {
            let e = scene.spawn("Probe", None);
            scene.insert(
                e,
                ReflectionProbe {
                    mode,
                    ..Default::default()
                },
            );
        }
        let summary = lights_summary(&scene);
        let value = |label: &str| {
            summary
                .iter()
                .find(|(l, _, _)| *l == label)
                .map(|(_, v, _)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(value("Directional"), "1");
        assert_eq!(value("Point"), "2");
        assert_eq!(value("Spot"), "0", "a disabled light isn't counted");
        assert_eq!(value("Casting Shadows"), "2");
        assert_eq!(
            value("Reflection Probes"),
            "0 baked, 1 realtime, 1 not baked yet"
        );
        assert_eq!(value("Light Probes"), "75 in 1 group, 1 not baked yet");
    }
}
