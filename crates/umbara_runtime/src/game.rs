//! A built game running: its pak, the scene it is in and the scripts moving it. The player
//! drives it with the window's input and draws what [`Game::frame`] gives.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use umbara_assets::AssetCache;
use umbara_assets::pak::Pak;
use umbara_render::{Renderer, Target};
use umbara_scene::settings::{GraphicsSettings, PhysicsSettings};
use umbara_scene::{Scene, SceneData};

use umbara_script::{Input, InputActions, LogLine, Runtime, ScriptCode, ScriptSource};

use crate::frame;

pub struct Game {
    pub scene: Scene,
    /// Shared with the threads loading scenes.
    pak: Arc<Pak>,
    cache: AssetCache,
    /// Frames left before the assets only the last scene read are let go.
    letting_go: Option<u32>,
    runtime: Runtime,
    /// What went wrong switching scenes, for the log.
    notes: Vec<LogLine>,
    /// The project's graphics settings (scripts may change them).
    pub graphics: GraphicsSettings,
    frame: frame::FrameState,
    audio: umbara_audio::Audio,
    /// The interface: which button the pointer is over or holds.
    pub ui: crate::ui::UiState,
    /// The screen's size in pixels, as the last frame drew it, and pixels per point of the
    /// pointer's position (the window's scale).
    screen: [u32; 2],
    pixels_per_point: f32,
    /// A scene just started: its first frame readies the GPU for all of it first.
    prewarm: bool,
    /// Scenes loading over several frames (`Scene.load_async`).
    loads: Vec<crate::loading::SceneLoad>,
    /// Gamepads' vibrations scripts asked for, for the host (`take_rumbles`).
    rumbles: Vec<umbara_script::Rumble>,
    /// The first scene loading behind the splash ([`Game::new_loading`]).
    startup: Option<crate::loading::SceneLoad>,
    /// Seconds left of the fade from black the first scene comes in with after the splash
    /// (0: none).
    fade_in: f32,
    /// The interface as `ui_items` last laid it out, until it's handed back drawn: the screen
    /// and the state it was laid out for, and how many of the items are its (the rest are
    /// the fade's).
    ui_laid: Option<([f32; 2], crate::ui::UiState, usize)>,
    /// The interface the last frame drew, handed back: the next update reacts to it rather
    /// than laying it out again, if the screen and the state are still those.
    ui_drawn: Option<([f32; 2], crate::ui::UiState, Vec<crate::ui::UiItem>)>,
}

/// How long the first scene takes to come in from black after the splash (seconds).
pub const SPLASH_FADE: f32 = 0.25;

/// Frames a scene runs before the assets only the scene before it read are let go (what it
/// reads meanwhile, it takes back from them).
const LET_GO_AFTER: u32 = 120;

/// Scripts and prefabs from the pak.
struct PakSource<'a>(&'a Pak);

impl ScriptSource for PakSource<'_> {
    fn script(&self, guid: &str) -> Result<ScriptCode, String> {
        // Missing, or damaged (its bytecode never reaches the VM then).
        let code = self.0.read(&format!("script/{guid}"))?;
        Ok(ScriptCode {
            name: self.0.asset_path(guid).unwrap_or(guid).to_owned(),
            code,
            file: None,
        })
    }

    fn prefab(&self, guid: &str) -> Option<SceneData> {
        let bytes = self.0.get(&format!("prefab/{guid}"))?;
        ron::from_str(std::str::from_utf8(&bytes).ok()?).ok()
    }

    fn modules(&self) -> Vec<ScriptCode> {
        self.0
            .manifest()
            .assets
            .iter()
            .filter(|a| a.kind == "script")
            .filter_map(|a| self.script(&a.guid).ok())
            .collect()
    }

    fn scripts(&self) -> Vec<(String, ScriptCode)> {
        self.0
            .manifest()
            .assets
            .iter()
            .filter(|a| a.kind == "script")
            .filter_map(|a| Some((a.guid.clone(), self.script(&a.guid).ok()?)))
            .collect()
    }

    fn data_files(&self) -> Vec<umbara_script::data::DataFile> {
        self.0
            .manifest()
            .assets
            .iter()
            .filter(|a| a.kind == "data")
            .filter_map(|a| {
                let bytes = self.0.get(&format!("data/{}", a.guid))?;
                Some(umbara_script::data::DataFile {
                    guid: a.guid.clone(),
                    path: a.path.trim_start_matches("Assets/").to_owned(),
                    text: String::from_utf8(bytes).ok()?,
                })
            })
            .collect()
    }

    fn post_profiles(&self) -> Vec<(String, umbara_scene::components::PostProfile)> {
        use umbara_assets::AssetSource;
        self.0
            .manifest()
            .assets
            .iter()
            .filter(|a| a.kind == "text" && a.path.ends_with(".upost"))
            .filter_map(|a| {
                let text = self.0.load_text(&a.guid).ok()?;
                let p = umbara_scene::components::PostProfile::from_ron(&text).ok()?;
                Some((a.guid.clone(), p))
            })
            .collect()
    }
}

/// The project's input actions, as the build kept them (the default ones if none).
fn input_actions(pak: &Pak) -> InputActions {
    InputActions::from_ron(&pak.manifest().input).unwrap_or_default()
}

/// The scene `guid` of the pak: its name and its text.
fn scene_text(pak: &Pak, guid: &str) -> Result<(String, String), String> {
    let text = pak.read(&format!("scene/{guid}"))?;
    let text = String::from_utf8(text).map_err(|e| e.to_string())?;
    let name = pak
        .asset_path(guid)
        .and_then(|p| p.rsplit('/').next())
        .and_then(|f| f.strip_suffix(".uscene"))
        .unwrap_or("Scene")
        .to_owned();
    Ok((name, text))
}

/// The scene named `name` (as `Scene.load` names it): its name and text.
fn named_scene_text(pak: &Pak, name: &str) -> Result<(String, String), String> {
    let guid = pak
        .scene_named(name)
        .map(str::to_owned)
        .ok_or_else(|| format!("the game has no scene \"{name}\""))?;
    scene_text(pak, &guid)
}

/// The scene `guid` of the pak, and its scripts' runtime.
fn open(pak: &Pak, guid: &str) -> Result<(Scene, Runtime), String> {
    let (name, text) = scene_text(pak, guid)?;
    let scene = Scene::from_ron(name, &text)?;
    let runtime = runtime_for(pak, &scene)?;
    Ok((scene, runtime))
}

/// The variable a built game is started with to be debugged: the port of this computer it
/// listens on for Visual Studio Code (`UMBARA_DEBUG_PORT=21110`).
pub const DEBUG_PORT_VARIABLE: &str = "UMBARA_DEBUG_PORT";

/// The scripts' debugger, for a game started to be debugged (`DEBUG_PORT_VARIABLE`): one for
/// all its scenes, listening from the first.
fn script_debugger() -> Option<&'static umbara_script::Debugger> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        static DEBUGGER: std::sync::OnceLock<Option<umbara_script::Debugger>> =
            std::sync::OnceLock::new();
        DEBUGGER
            .get_or_init(|| {
                let port = std::env::var(DEBUG_PORT_VARIABLE)
                    .ok()?
                    .trim()
                    .parse()
                    .ok()?;
                let d = umbara_script::Debugger::new();
                match umbara_script::debugger::serve(d.clone(), port) {
                    Ok(port) => {
                        eprintln!("Scripts can be debugged on port {port}");
                        Some(d)
                    }
                    Err(e) => {
                        eprintln!("The script debugger can't listen on port {port}: {e}");
                        None
                    }
                }
            })
            .as_ref()
    }
    #[cfg(target_arch = "wasm32")]
    None
}

/// The scripts' runtime for `scene`, with the game's input actions and layers.
fn runtime_for(pak: &Pak, scene: &Scene) -> Result<Runtime, String> {
    let mut runtime = match script_debugger() {
        Some(d) => Runtime::new_debugged(scene, &PakSource(pak), d)?,
        None => Runtime::new(scene, &PakSource(pak))?,
    };
    runtime.set_input_actions(input_actions(pak));
    if !pak.manifest().layers.is_empty() {
        runtime.set_layers(&pak.manifest().layers);
    }
    Ok(runtime)
}

impl Game {
    /// The game in `pak`, in its first scene, its scripts loaded (problems with a script are
    /// logged, as in the editor, and the rest runs).
    pub fn new(pak: Pak) -> Result<Game, String> {
        let guid = pak.manifest().main_scene.clone();
        let (scene, runtime) = open(&pak, &guid)?;
        Ok(Game::with(pak, scene, runtime))
    }

    /// The game in `pak`, its first scene loading in the background ([`load_step`] reads it
    /// and loads what it draws with, a little each frame, behind the splash); it starts
    /// there with [`begin`] (or its first update).
    ///
    /// [`load_step`]: Game::load_step
    /// [`begin`]: Game::begin
    pub fn new_loading(pak: Pak) -> Result<Game, String> {
        let guid = pak.manifest().main_scene.clone();
        let (name, text) = scene_text(&pak, &guid)?;
        let empty = Scene::new(name.clone());
        let runtime = runtime_for(&pak, &empty)?;
        let mut game = Game::with(pak, empty, runtime);
        let src = game.pak.clone();
        game.startup = Some(crate::loading::SceneLoad::start_with(
            0, &name, false, text, src,
        ));
        Ok(game)
    }

    /// The first scene's load going on for up to `budget`: how far it is (0 to 1; 1 when
    /// there's none).
    pub fn load_step(&mut self, budget: std::time::Duration) -> f32 {
        match &mut self.startup {
            Some(load) => load.step(&*self.pak, &mut self.cache, budget),
            None => 1.0,
        }
    }

    /// The first scene is loaded (or there's none to wait for).
    pub fn loaded(&self) -> bool {
        self.startup.as_ref().is_none_or(|l| l.finished())
    }

    /// Into the first scene, loaded behind the splash (what's left of it loaded now): its
    /// scripts start. Nothing when it already began.
    pub fn begin(&mut self) {
        let Some(mut load) = self.startup.take() else {
            return;
        };
        while !load.finished() {
            load.step(
                &*self.pak,
                &mut self.cache,
                std::time::Duration::from_millis(50),
            );
        }
        // Another scene: what the splash drew isn't it.
        self.ui_drawn = None;
        match load.take() {
            Ok(scene) => self.enter(scene, &load.name, false),
            Err(e) => self.error(format!("{}: {e}", load.name)),
        }
        // Out of the splash's black: the scene fades in.
        self.fade_in = SPLASH_FADE;
    }

    fn with(pak: Pak, scene: Scene, mut runtime: Runtime) -> Game {
        runtime.set_app_info(umbara_script::app::AppInfo {
            editor: false,
            name: pak.manifest().name.clone(),
            version: pak.manifest().version.clone(),
            language: crate::locale::system_language(),
        });
        let graphics = GraphicsSettings::from_toml(&pak.manifest().graphics);
        runtime.set_graphics(&graphics);
        runtime.set_physics_settings(&PhysicsSettings::from_toml(&pak.manifest().physics));
        let audio = umbara_audio::Audio::new();
        let notes = audio
            .error()
            .map(|e| LogLine {
                level: umbara_script::Level::Warning,
                text: e.to_owned(),
            })
            .into_iter()
            .collect();
        Game {
            scene,
            pak: Arc::new(pak),
            graphics,
            cache: AssetCache::default(),
            letting_go: None,
            runtime,
            notes,
            frame: frame::FrameState::default(),
            audio,
            ui: crate::ui::UiState::default(),
            screen: [0, 0],
            pixels_per_point: 1.0,
            prewarm: true,
            loads: Vec::new(),
            rumbles: Vec::new(),
            startup: None,
            fade_in: 0.0,
            ui_laid: None,
            ui_drawn: None,
        }
    }

    /// Where `Save` keeps its slots (without it, saves last as long as the game runs).
    pub fn set_saves_dir(&mut self, dir: PathBuf) {
        self.runtime.set_saves(umbara_script::save::Saves::at(dir));
    }

    /// `Save`'s slots kept by `store` (in a browser, the page's storage).
    /// Where scripts' `Http` and `Net` go (the system's sockets unless given another: a
    /// browser's).
    pub fn set_net_host(&mut self, host: Box<dyn umbara_script::net::NetHost>) {
        self.runtime.set_net_host(host);
    }

    /// The web page the game runs in, for scripts' `Page` (none unless given one).
    pub fn set_page_host(&mut self, host: Box<dyn umbara_script::page::PageHost>) {
        self.runtime.set_page_host(host);
    }

    pub fn set_save_store(&mut self, store: Box<dyn umbara_script::save::SaveStore>) {
        self.runtime
            .set_saves(umbara_script::save::Saves::in_store(store));
    }

    /// Writes what scripts saved and hasn't been written yet (when the game stops).
    pub fn write_saves(&self) -> Result<(), String> {
        self.runtime.write_saves()
    }

    pub fn name(&self) -> &str {
        &self.pak.manifest().name
    }

    pub fn pak(&self) -> &Pak {
        &self.pak
    }

    /// One frame of the game: `dt` seconds have passed. A scene `Scene.load` asked for
    /// takes over at the end of the frame.
    /// The gamepads' vibrations scripts asked for since this was last asked, for
    /// `Gamepads::rumble`.
    pub fn take_rumbles(&mut self) -> Vec<umbara_script::Rumble> {
        std::mem::take(&mut self.rumbles)
    }

    pub fn update(&mut self, dt: f32, input: &Input) {
        // What `ui_items` laid out before this update is no longer the interface.
        self.ui_laid = None;
        // The first scene, if it's still loading: the game can't go on without it.
        self.begin();
        // The fade from the splash, in real time (whatever the game's time scale).
        self.fade_in = (self.fade_in - dt.max(0.0)).max(0.0);
        // The terrains' data (their colliders and scripts read it).
        crate::terrain::ensure(&self.scene, &*self.pak);
        // The meshes colliders wait for.
        for r in self.runtime.wanted_meshes() {
            if let Some(m) = self.cache.mesh(&*self.pak, &r) {
                self.runtime.provide_mesh(&r, m);
            }
        }
        for r in self.runtime.wanted_animators() {
            match crate::frame::animator(&*self.pak, &mut self.cache, &r) {
                Some(c) => self.runtime.provide_animator(&r, c),
                None => self.runtime.missing_animation(&r, "animator controller"),
            }
        }
        for r in self.runtime.wanted_animation_clips() {
            match crate::frame::animation_clip(&*self.pak, &mut self.cache, &r) {
                Some(c) => self.runtime.provide_animation_clip(&r, c),
                None => self.runtime.missing_animation(&r, "animation clip"),
            }
        }
        for r in self.runtime.wanted_physics_materials() {
            if let Some(m) = crate::frame::physics_material(&*self.pak, &mut self.cache, &r) {
                self.runtime.provide_physics_material(&r, m);
            }
        }
        if let Some(g) = self.runtime.wanted_navmesh(&self.scene) {
            self.runtime
                .provide_navmesh(&g, umbara_assets::AssetSource::load_navmesh(&*self.pak, &g));
        }
        // The interface first: what happened to its elements reaches their scripts this frame,
        // and the game doesn't see what the interface took.
        let screen = [self.screen[0] as f32, self.screen[1] as f32];
        // No pointer for it while the mouse is locked (held in the middle for the camera: a
        // crosshair there mustn't take the game's clicks) or off the view.
        let pointer = egui::pos2(input.mouse[0], input.mouse[1]) * self.pixels_per_point;
        let on_view =
            pointer.x >= 0.0 && pointer.y >= 0.0 && pointer.x < screen[0] && pointer.y < screen[1];
        let pointer = (on_view && !self.runtime.cursor().locked).then_some(pointer);
        let ui_scope = umbara_assets::profile::scope("Interface");
        let ui_input = crate::ui::ui_input(input, pointer);
        let drawn = self
            .ui_drawn
            .take()
            .filter(|(at, state, _)| *at == screen && *state == self.ui);
        let events = match drawn {
            Some((_, _, items)) => {
                crate::ui::interact_laid(&mut self.scene, screen, &ui_input, &mut self.ui, &items)
            }
            None => crate::ui::interact(&mut self.scene, screen, &ui_input, &mut self.ui),
        };
        crate::ui::send_events(&self.scene, &mut self.runtime, events);
        crate::ui::tell_scripts(&self.scene, &mut self.runtime, &self.ui);
        drop(ui_scope);
        let mut input = crate::ui::game_input(input, &self.ui);
        // The view's size, if the host didn't say: as the last frame drew it.
        if input.screen == [0.0, 0.0] {
            input.screen = [
                self.screen[0] as f32 / self.pixels_per_point,
                self.screen[1] as f32 / self.pixels_per_point,
            ];
        }
        self.runtime.update(&mut self.scene, dt, &input);
        {
            let _s = umbara_assets::profile::scope("Interface");
            crate::ui::hear_scripts(&self.scene, &mut self.runtime, &mut self.ui);
        }
        if let Some(g) = self.runtime.take_graphics() {
            self.graphics = g;
        }
        self.rumbles.extend(self.runtime.take_rumbles());
        // Sound: what scripts asked for, and sources following their entities.
        let audio_scope = umbara_assets::profile::scope("Audio");
        let commands = self.runtime.take_audio_commands();
        let (pak, cache) = (&*self.pak, &mut self.cache);
        self.audio
            .update(&self.scene, commands, &mut |g| cache.audio(pak, g));
        // Sounds behind walls, muffled: the occlusion rays through the game's physics.
        let runtime = &self.runtime;
        self.audio
            .occlude(&self.scene, dt, &mut |from, to, mask, skip| {
                runtime.blocked(from, to, mask, skip)
            });
        self.audio.set_volume(self.runtime.audio_volume());
        // Effects and voices stand still with time (a pause menu).
        self.audio.set_time_scale(self.runtime.time_scale());
        self.runtime
            .set_audio_playing(self.audio.playing_in(&self.scene));
        self.runtime
            .set_audio_times(self.audio.times_in(&self.scene));
        drop(audio_scope);
        for w in self.audio.take_warnings() {
            self.notes.push(LogLine {
                level: umbara_script::Level::Warning,
                text: w,
            });
        }
        // Scenes scripts asked for: at once, or over the next frames.
        for r in self.runtime.take_scene_requests() {
            let text = named_scene_text(&self.pak, &r.name);
            match (r.op, text) {
                (None, Ok((name, text))) => match Scene::from_ron(name.clone(), &text) {
                    Ok(next) => self.enter(next, &name, r.additive),
                    Err(e) => self.error(format!("{name}: {e}")),
                },
                (None, Err(e)) => self.error(format!("Scene.load: {e}")),
                (Some(op), Ok((name, text))) => {
                    self.loads.push(crate::loading::SceneLoad::start_with(
                        op,
                        &name,
                        r.additive,
                        text,
                        self.pak.clone(),
                    ))
                }
                (Some(op), Err(e)) => self.loads.push(crate::loading::SceneLoad::failed(
                    op, &r.name, r.additive, e,
                )),
            }
        }
        self.step_loads();
    }

    /// Asynchronous loads go on (a few milliseconds a frame); one done takes over when its
    /// scripts allow.
    fn step_loads(&mut self) {
        let mut i = 0;
        while i < self.loads.len() {
            let load = &mut self.loads[i];
            let p = load.step(
                &*self.pak,
                &mut self.cache,
                std::time::Duration::from_millis(4),
            );
            let op = load.op;
            if !load.finished() {
                self.runtime.set_load_progress(op, p * 0.9);
                i += 1;
                continue;
            }
            self.runtime.set_load_progress(op, 0.9);
            if !self.runtime.activation_allowed(op) {
                i += 1;
                continue;
            }
            let mut load = self.loads.remove(i);
            match load.take() {
                Ok(scene) => {
                    self.enter(scene, &load.name, load.additive);
                    self.runtime.finish_load(op, None);
                }
                Err(e) => {
                    self.error(format!("Scene.load_async: {e}"));
                    self.runtime.finish_load(op, Some(e));
                }
            }
        }
    }

    /// `next` takes over (what lives on goes into it), or joins the scene (`additive`).
    fn enter(&mut self, next: Scene, name: &str, additive: bool) {
        let source = PakSource(&self.pak);
        if additive {
            self.runtime
                .add_scene(&mut self.scene, &next, name, &source);
        } else {
            // The last scene's sounds stop, and the new one's sources are new (its entities
            // may have the same numbers as the last one's: they'd be taken for them); those
            // of what lives on go on.
            self.audio.reset(&self.scene);
            self.runtime.change_scene(&mut self.scene, next, &source);
            self.frame.reset();
            // The interface's focus, typing and open lists were the last scene's elements.
            self.ui = crate::ui::UiState::default();
            // What only the last scene read is let go once this one has run a while: what
            // it reads meanwhile is kept, not read again.
            self.cache.set_aside();
            self.letting_go = Some(LET_GO_AFTER);
        }
        self.prewarm = true;
    }

    fn error(&mut self, text: String) {
        self.notes.push(LogLine {
            level: umbara_script::Level::Error,
            text,
        });
    }

    /// How many pixels a point of the pointer's position is (the window's scale).
    pub fn set_pixels_per_point(&mut self, ppp: f32) {
        self.pixels_per_point = ppp.max(0.1);
    }

    /// The interface to draw over a `size` frame (pixels).
    pub fn ui_items(&mut self, size: [u32; 2]) -> Vec<crate::ui::UiItem> {
        self.screen = size;
        let screen = [size[0] as f32, size[1] as f32];
        let mut items = crate::ui::layout(&self.scene, screen, &self.ui);
        self.ui_laid = Some((screen, self.ui.clone(), items.len()));
        // The fade in from the splash: black over everything (the interface too), of no
        // entity, so nothing in the scene shows or hears of it.
        if self.fade_in > 0.0 {
            let screen = egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size[0] as f32, size[1] as f32),
            );
            let alpha = (self.fade_in / SPLASH_FADE).clamp(0.0, 1.0);
            items.push(crate::ui::UiItem {
                entity: umbara_scene::Entity::DANGLING,
                rect: screen,
                clip: screen,
                kind: crate::ui::UiKind::Image {
                    texture: String::new(),
                    color: egui::Color32::from_black_alpha((alpha * 255.0).round() as u8),
                    radius: 0.0,
                    blocks: false,
                    look: crate::ui::ImageLook::default(),
                    fx: None,
                },
                scroll: None,
                scale: 1.0,
                mask: None,
            });
        }
        items
    }

    /// The items [`Game::ui_items`] gave, once drawn: the next update reacts to them rather
    /// than laying the interface out again (nothing changes it between, unless its screen or
    /// state does). Ignored if an update came between.
    pub fn drawn_ui_items(&mut self, mut items: Vec<crate::ui::UiItem>) {
        if let Some((screen, state, n)) = self.ui_laid.take() {
            items.truncate(n);
            self.ui_drawn = Some((screen, state, items));
        }
    }

    /// The assets the game reads, for textures the interface shows.
    pub fn assets(&mut self) -> (&Pak, &mut AssetCache) {
        (&*self.pak, &mut self.cache)
    }

    /// The bindings players changed, if they changed this frame: to save.
    pub fn changed_bindings(&mut self) -> Option<BTreeMap<String, String>> {
        self.runtime
            .take_bindings_changed()
            .then(|| self.runtime.binding_overrides())
    }

    /// Bindings players changed in an earlier session.
    pub fn restore_bindings(&mut self, overrides: BTreeMap<String, String>) {
        self.runtime.set_binding_overrides(overrides);
    }

    /// The window as it is now, for `Screen` (each frame, before [`Game::update`]).
    pub fn set_window(&mut self, window: umbara_script::app::WindowInfo) {
        self.runtime.set_window(window);
    }

    /// What scripts asked of the window (full screen, a size) since the last call.
    pub fn take_window_request(&mut self) -> Option<umbara_script::app::WindowRequest> {
        self.runtime.take_window_request()
    }

    /// The frame rate scripts asked for (`App.target_fps`).
    pub fn target_fps(&self) -> Option<f64> {
        self.runtime.target_fps()
    }

    /// The window gained or lost focus, or was minimized or brought back.
    pub fn app_event(&mut self, e: umbara_script::app::AppEvent) {
        self.runtime.app_event(e);
    }

    /// A script called `App.quit()`.
    pub fn quit_requested(&self) -> bool {
        self.runtime.quit_requested()
    }

    /// The game stops: scripts hear it (`on_application_quit`) and saves are written.
    pub fn quit(&mut self) {
        self.ui_drawn = None;
        self.runtime.quit(&mut self.scene);
    }

    /// What the scripts want of the pointer (locked, shown).
    pub fn cursor(&self) -> umbara_script::Cursor {
        self.runtime.cursor()
    }

    /// What the scripts logged since the last call.
    pub fn take_logs(&mut self) -> Vec<LogLine> {
        let mut out = std::mem::take(&mut self.notes);
        out.extend(self.runtime.take_logs());
        out
    }

    /// How busy physics is.
    pub fn physics_stats(&self) -> umbara_physics::PhysicsStats {
        self.runtime.physics_stats()
    }

    pub fn script_count(&self) -> usize {
        self.runtime.instance_count()
    }

    /// What each camera draws this frame, into an image of `size` pixels, `dt` seconds after
    /// the last.
    pub fn frame(&mut self, size: [u32; 2], dt: f32) -> Vec<frame::CameraDraw> {
        self.screen = size;
        if let Some(n) = &mut self.letting_go {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.letting_go = None;
                self.cache.let_go();
            }
        }
        // A game playing: what's static is merged.
        self.frame.set_static_batching(true);
        frame::cameras(
            &self.scene,
            &*self.pak,
            &mut self.cache,
            &mut self.frame,
            &self.graphics,
            frame::FrameInput { size, dt },
            &|_| false,
        )
    }

    /// Draws the frame into `target`.
    pub fn draw(&mut self, renderer: &mut Renderer, target: &mut Target, dt: f32) {
        let cams = self.frame(target.size, dt);
        // A scene's first frame: its pipelines compiled at once (on every core), not one by
        // one as things come into view.
        if std::mem::take(&mut self.prewarm) {
            for c in &cams {
                // What's out of view too: its pipelines made now, not when it comes in.
                let all: Vec<_> = c.items.iter().chain(&c.resident).cloned().collect();
                renderer.prewarm(&c.view, &all);
            }
        }
        frame::draw(renderer, target, &mut self.frame, &cams);
    }
}

/// Where a game keeps what players set (rebound controls): the user's settings folder.
pub fn settings_dir(game: &str) -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }?;
    Some(base.join(crate::export::file_name(game)))
}

/// The bindings players changed, saved in `dir`.
pub fn load_bindings(dir: &std::path::Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(dir.join("bindings.toml"))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_bindings(dir: &std::path::Path, b: &BTreeMap<String, String>) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let text = toml::to_string(b).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("bindings.toml"), text).map_err(|e| e.to_string())
}
