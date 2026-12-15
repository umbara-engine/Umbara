//! The Umbara player: opens a window and runs the game in the `.upak` beside it (or the one
//! given as its first argument). Every built game is this program and its pak.
//!
//! It draws as the editor does (umbara_render on wgpu: Vulkan, Metal or DX12), into a target
//! that is then copied to the window. Keys reach the scripts named as in the editor.
//!
//! `UMBARA_PLAYER_SHOT=out.png` saves the 60th frame to `out.png` and quits: a smoke test of a
//! build that needs no one to look at the window. `UMBARA_PLAYER_FPS=out.txt` plays sixty
//! frames to settle, then three seconds without VSync, writes the frames a second and where
//! each frame's time went to `out.txt`, and quits.
//!
//! In a browser (`wasm32`) the page starts it ([`web::start`]) with the pak it downloaded, and
//! it draws with WebGPU into the page's canvas.

// A game opens its window, not a console.
#![windows_subsystem = "windows"]

mod keys;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
mod web_net;
#[cfg(target_arch = "wasm32")]
mod web_page;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use web_time::Instant;

#[cfg(not(target_arch = "wasm32"))]
use umbara_assets::pak::Pak;
use umbara_render::{Renderer, Target, wgpu};
use umbara_runtime::Game;
#[cfg(not(target_arch = "wasm32"))]
use umbara_runtime::export::pak_candidates;
use umbara_script::{Cursor, Input, Level};
use winit::application::ApplicationHandler;
#[cfg(not(target_arch = "wasm32"))]
use winit::dpi::LogicalSize;
use winit::event::{
    DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::ActiveEventLoop;
#[cfg(not(target_arch = "wasm32"))]
use winit::event_loop::EventLoop;
use winit::keyboard::PhysicalKey;
use winit::window::{CursorGrabMode, Fullscreen, Window, WindowId};

/// The engine's icon: a game's window has it when the game has none of its own.
#[cfg(not(target_arch = "wasm32"))]
const ENGINE_ICON: &[u8] = include_bytes!("../../umbara_editor/assets/app-icon/umbara-256.png");

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    let result = run();
    if let Err(e) = result {
        report_fatal(&e);
        std::process::exit(1);
    }
}

/// In the browser the page starts the game, once it has its pak: [`web::start`].
#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn run() -> Result<(), String> {
    let pak_path = find_pak().ok_or_else(|| {
        "There is no game to play: put a .upak next to the player, named as it, or pass one as \
         the first argument"
            .to_owned()
    })?;
    let pak = Pak::open(&pak_path)?;
    let shot = std::env::var_os("UMBARA_PLAYER_SHOT").map(PathBuf::from);
    let timing = std::env::var_os("UMBARA_PLAYER_FPS").map(|p| Timing {
        path: PathBuf::from(p),
        start: None,
        frames: Vec::new(),
    });
    // With the splash, the first scene loads behind it; a screenshot or a timing is of the
    // game itself.
    let splash = pak.manifest().window.splash && shot.is_none() && timing.is_none();
    let mut game = if splash {
        Game::new_loading(pak)?
    } else {
        Game::new(pak)?
    };
    // Controls the player rebound in an earlier session.
    let settings = umbara_runtime::game::settings_dir(game.name());
    if let Some(dir) = &settings {
        game.restore_bindings(umbara_runtime::game::load_bindings(dir));
        game.set_saves_dir(dir.join("Saves"));
    }
    // What a panic says, kept for the error it's reported as (and printed as before).
    let printed = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Ok(mut p) = PANICKED.lock() {
            *p = Some(info.to_string());
        }
        printed(info);
    }));
    let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
    let mut player = Player::new(game, settings);
    player.shot = shot;
    player.timing = timing;
    if !splash {
        player.splash = None;
    }
    event_loop.run_app(&mut player).map_err(|e| e.to_string())?;
    if let Err(e) = player.game.write_saves() {
        eprintln!("umbara_player: the game couldn't be saved: {e}");
    }
    match player.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn find_pak() -> Option<PathBuf> {
    if let Some(arg) = std::env::args_os().nth(1) {
        return Some(PathBuf::from(arg));
    }
    let exe = std::env::current_exe().ok()?;
    pak_candidates(&exe).into_iter().find(|p| p.is_file())
}

/// `slot`'s value while its key is `key`; made again (by `make`) when the key changes.
fn kept_for<K: PartialEq, V>(slot: &mut Option<(K, V)>, key: K, make: impl FnOnce() -> V) -> &V {
    if slot.as_ref().is_some_and(|(k, _)| *k != key) {
        *slot = None;
    }
    &slot.get_or_insert_with(|| (key, make())).1
}

/// A display's refresh rate (60 if it doesn't say) and the sizes it can show, biggest and
/// fastest first.
fn display_modes(
    monitor: Option<&winit::monitor::MonitorHandle>,
) -> (f32, Vec<umbara_script::app::Resolution>) {
    let hz = |mhz: Option<u32>| mhz.map_or(60.0, |m| m as f32 / 1000.0);
    let mut resolutions: Vec<umbara_script::app::Resolution> = monitor
        .into_iter()
        .flat_map(winit::monitor::MonitorHandle::video_modes)
        .map(|m| umbara_script::app::Resolution {
            width: m.size().width,
            height: m.size().height,
            refresh_rate: m.refresh_rate_millihertz() as f32 / 1000.0,
        })
        .collect();
    resolutions.sort_by(|a, b| {
        (b.width * b.height)
            .cmp(&(a.width * a.height))
            .then(b.refresh_rate.total_cmp(&a.refresh_rate))
    });
    resolutions.dedup();
    (
        hz(monitor.and_then(winit::monitor::MonitorHandle::refresh_rate_millihertz)),
        resolutions,
    )
}

/// The display the window was on, its refresh rate and the sizes it can show.
type Display = Option<(
    Option<winit::monitor::MonitorHandle>,
    (f32, Vec<umbara_script::app::Resolution>),
)>;

/// With no console, a fatal error goes to a file beside the player (or the temp folder).
#[cfg(not(target_arch = "wasm32"))]
fn report_fatal(e: &str) {
    eprintln!("umbara_player: {e}");
    let name = "umbara_player-error.txt";
    let beside = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)));
    let written = beside.is_some_and(|p| std::fs::write(p, e).is_ok());
    if !written {
        let _ = std::fs::write(std::env::temp_dir().join(name), e);
    }
}

/// Frames timed (`UMBARA_PLAYER_FPS`): where to write the result, when timing began, each
/// frame's scopes.
struct Timing {
    path: PathBuf,
    start: Option<Instant>,
    frames: Vec<umbara_assets::profile::Frame>,
}

struct Gfx {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    target: Option<Target>,
    ui: umbara_runtime::ui::UiPainter,
    adapter: wgpu::Adapter,
    /// The surface's format for SDR.
    sdr_format: wgpu::TextureFormat,
    /// HDR output, while the surface is configured for it; the interface is then drawn apart
    /// (`overlay`) and laid over the picture as it's presented.
    hdr: Option<umbara_render::hdr::HdrSurface>,
    overlay: Option<umbara_render::hdr::Overlay>,
    /// The HDR settings the surface was last configured for (Auto or not, paper white, peak),
    /// and whether the window could show HDR then (`Graphics.hdr_supported`).
    hdr_asked: Option<(Option<bool>, f32, f32)>,
    hdr_supported: bool,
    /// Why the GPU was lost, once it is (said by wgpu, from any thread).
    lost: Arc<std::sync::Mutex<Option<String>>>,
}

struct Player {
    game: Game,
    gfx: Option<Gfx>,
    window: Option<Arc<Window>>,
    input: Input,
    gamepads: umbara_runtime::Gamepads,
    last: Instant,
    error: Option<String>,
    /// Stopped by a panic or a lost GPU (see [`Player::guarded`]).
    stopped: bool,
    /// Where rebound controls are kept.
    settings: Option<PathBuf>,
    frames: u64,
    /// Where to save the 60th frame before quitting (`UMBARA_PLAYER_SHOT`).
    shot: Option<PathBuf>,
    /// Frames being timed (`UMBARA_PLAYER_FPS`).
    timing: Option<Timing>,
    /// What the window's display can show, as last read.
    display: Display,
    /// Frame generation's frames shown for each drawn: as chosen after the last frame.
    fg_multiplier: u32,
    fg_choice: umbara_runtime::framegen::FrameGenChoice,
    quit: bool,
    /// The engine's splash, while it shows before the game (as Build Settings asks), and its
    /// sound.
    splash: Option<umbara_runtime::splash::Splash>,
    splash_sound: Option<umbara_runtime::splash::SoundPlaying>,
    /// The pointer as the window has it (what scripts asked, while the window has focus).
    cursor: Cursor,
    focused: bool,
    /// Minimized (or the window is out of sight): the game goes on, not drawn, at
    /// [`HIDDEN_FPS`].
    hidden: bool,
    /// The window moved or changed size: what its display shows (HDR) is read again.
    display_changed: bool,
    /// Where the pointer is is known (it moved in the window since it came in): its first
    /// move only tells where it is, not a move of the mouse.
    pointer_known: bool,
    /// The window has been shown. It opens hidden, and shows once its first frame is drawn:
    /// while the GPU was being set up, the system painted it white.
    shown: bool,
    /// The GPU while it's being set up (in the browser that's asynchronous): taken when it's
    /// ready.
    pending: Rc<RefCell<Option<Result<Gfx, String>>>>,
}

/// How often a game out of sight is updated (it isn't drawn).
const HIDDEN_FPS: f64 = 20.0;

/// The pointer at `p` (points): moved by how far it went, unless where it was isn't `known`
/// (it just came into the window: it only says where it is).
fn pointer_moved(input: &mut Input, p: [f32; 2], known: bool) {
    if known {
        let [x, y] = input.mouse;
        // Up is positive, as for the mouse axes.
        input.mouse_delta[0] += p[0] - x;
        input.mouse_delta[1] -= p[1] - y;
    }
    input.mouse = p;
}

/// Every key and button held let go of (the window lost the focus: their releases go
/// elsewhere), each released this frame as scripts expect.
fn let_go(input: &mut Input) {
    let held: Vec<String> = input.down.drain().collect();
    input.released.extend(held);
    for (i, b) in input.buttons.iter_mut().enumerate() {
        if std::mem::take(b) {
            input.released.insert(format!("mouse{i}"));
        }
    }
}

impl Player {
    fn new(game: Game, settings: Option<PathBuf>) -> Player {
        let splash = game
            .pak()
            .manifest()
            .window
            .splash
            .then(umbara_runtime::splash::Splash::default);
        Player {
            game,
            gfx: None,
            window: None,
            input: Input::default(),
            gamepads: umbara_runtime::Gamepads::new(),
            last: Instant::now(),
            error: None,
            stopped: false,
            settings,
            frames: 0,
            shot: None,
            timing: None,
            display: None,
            fg_multiplier: 1,
            fg_choice: Default::default(),
            quit: false,
            splash,
            splash_sound: None,
            cursor: Cursor::default(),
            focused: true,
            hidden: false,
            display_changed: false,
            pointer_known: false,
            shown: false,
            pending: Rc::default(),
        }
    }

    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let settings = self.game.pak().manifest().window.clone();
        let mut attrs = Window::default_attributes()
            .with_title(self.game.name())
            .with_resizable(settings.resizable);
        // In the browser it's the page's canvas, as big as the page makes it.
        #[cfg(target_arch = "wasm32")]
        {
            use winit::platform::web::WindowAttributesExtWebSys;
            // A page without one gets one, at its end.
            let canvas = web::canvas();
            attrs = attrs
                .with_append(canvas.is_none())
                .with_canvas(canvas)
                .with_prevent_default(true)
                .with_focusable(true);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            attrs = attrs.with_inner_size(LogicalSize::new(
                settings.width.max(64),
                settings.height.max(64),
            ));
            if settings.fullscreen {
                attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(None)));
            }
            attrs = attrs.with_window_icon(self.icon()).with_visible(false);
        }
        let window = Arc::new(event_loop.create_window(attrs).map_err(|e| e.to_string())?);
        #[cfg(target_arch = "wasm32")]
        let (instance, surface) = {
            use winit::platform::web::WindowExtWebSys;
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::BROWSER_WEBGPU,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            let canvas = window.canvas().ok_or("the page has no canvas")?;
            let surface = instance
                .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
                .map_err(|e| e.to_string())?;
            (instance, surface)
        };
        #[cfg(not(target_arch = "wasm32"))]
        let (instance, surface) = {
            let instance = wgpu::Instance::new(
                umbara_render::gpu::instance_descriptor()
                    .with_display_handle(Box::new(event_loop.owned_display_handle())),
            );
            let surface = instance
                .create_surface(window.clone())
                .map_err(|e| e.to_string())?;
            (instance, surface)
        };
        let size = window.inner_size();
        let made = make_gfx(
            instance,
            surface,
            [size.width, size.height],
            self.game.graphics.vsync,
        );
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.gfx = Some(pollster::block_on(made)?);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let slot = self.pending.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let gfx = made.await;
                *slot.borrow_mut() = Some(gfx);
            });
        }
        self.window = Some(window);
        self.last = Instant::now();
        Ok(())
    }

    /// The game's icon on its window's title bar (and the taskbar while it runs); without one,
    /// the engine's, as its file has.
    #[cfg(not(target_arch = "wasm32"))]
    fn icon(&self) -> Option<winit::window::Icon> {
        let icon_guid = self.game.pak().manifest().icon.clone();
        let game_icon = (!icon_guid.is_empty())
            .then(|| umbara_assets::AssetSource::load_image(self.game.pak(), &icon_guid).ok())
            .flatten()
            .map(|img| img.decoded());
        let img = game_icon.or_else(|| umbara_assets::pak::decode_image(ENGINE_ICON).ok())?;
        winit::window::Icon::from_rgba(img.rgba, img.width, img.height).ok()
    }

    /// The GPU, once it's ready: sized as the window is by then.
    fn take_pending(&mut self) {
        let Some(made) = self.pending.borrow_mut().take() else {
            return;
        };
        match made {
            Ok(gfx) => {
                self.gfx = Some(gfx);
                if let Some(size) = self.window.as_ref().map(|w| w.inner_size()) {
                    self.resize(size.width, size.height);
                }
                self.last = Instant::now();
            }
            Err(e) => self.fail(e),
        }
    }

    /// The game can't go on: it says why and stops.
    fn fail(&mut self, e: String) {
        #[cfg(target_arch = "wasm32")]
        web::show_error(&e);
        self.error = Some(e);
        self.quit = true;
    }

    fn resize(&mut self, width: u32, height: u32) {
        if let Some(g) = &mut self.gfx
            && width > 0
            && height > 0
        {
            g.config.width = width;
            g.config.height = height;
            g.surface.configure(&g.device, &g.config);
        }
        self.display_changed = true;
    }

    /// HDR output as the graphics settings ask (scripts may change them) and the window's
    /// display allows: the surface configured again when that changes; SDR where it can't be
    /// had.
    fn apply_hdr(&mut self) {
        use umbara_render::hdr;
        let Some(g) = &mut self.gfx else {
            return;
        };
        let s = &self.game.graphics;
        let asked = (s.hdr_output.asked(), s.paper_white, s.peak_brightness);
        if g.hdr_asked == Some(asked) && !std::mem::take(&mut self.display_changed) {
            return;
        }
        g.hdr_asked = Some(asked);
        let caps = g.surface.get_capabilities(&g.adapter);
        let display = g.surface.display_hdr_info(&g.adapter);
        let request = |auto| hdr::HdrRequest {
            auto,
            paper_white: s.paper_white,
            peak: s.peak_brightness,
        };
        let formats = &caps.format_capabilities;
        g.hdr_supported = hdr::choose(formats, &display, request(false)).is_some();
        let chosen = asked
            .0
            .and_then(|auto| hdr::choose(formats, &display, request(auto)));
        let (format, color_space) = match chosen {
            Some(h) => (h.format, h.color_space),
            None => (g.sdr_format, wgpu::SurfaceColorSpace::Auto),
        };
        if (format, color_space) != (g.config.format, g.config.color_space) {
            log(
                Level::Info,
                &match chosen {
                    Some(h) => format!(
                        "HDR output: {:?} {:?}, peak {:.1}x paper white",
                        h.format, h.color_space, h.headroom
                    ),
                    None => "SDR output".to_owned(),
                },
            );
            g.config.format = format;
            g.config.color_space = color_space;
            g.surface.configure(&g.device, &g.config);
            // The interface drawn into the surface (SDR), or apart for HDR.
            let ui_format = if chosen.is_some() {
                hdr::OVERLAY_FORMAT
            } else {
                format
            };
            g.ui = umbara_runtime::ui::UiPainter::new(&g.device, ui_format);
        }
        g.hdr = chosen;
        if chosen.is_none() {
            g.overlay = None;
        }
    }

    /// The window as scripts see it (`Screen`).
    fn window_info(&mut self) -> Option<umbara_script::app::WindowInfo> {
        let w = self.window.as_ref()?;
        let size = w.inner_size();
        let monitor = w.current_monitor();
        // What the display can show, read when the window is on another one: asking the
        // system for its modes takes tens of milliseconds.
        let (refresh_rate, resolutions) = kept_for(&mut self.display, monitor.clone(), || {
            display_modes(monitor.as_ref())
        });
        Some(umbara_script::app::WindowInfo {
            fullscreen: w.fullscreen().is_some(),
            size: [size.width, size.height],
            scale: w.scale_factor() as f32,
            refresh_rate: *refresh_rate,
            resolutions: resolutions.clone(),
            hdr: self.gfx.as_ref().is_some_and(|g| g.hdr_supported),
        })
    }

    /// Full screen and sizes scripts asked for (`Screen`): full screen at a size the display
    /// has is that mode; otherwise it covers the display as it is.
    fn apply_window_request(&mut self) {
        let Some(req) = self.game.take_window_request() else {
            return;
        };
        let Some(w) = &self.window else {
            return;
        };
        let fullscreen = req.fullscreen.unwrap_or(w.fullscreen().is_some());
        if fullscreen {
            let mode = req.size.and_then(|[width, height]| {
                w.current_monitor()?
                    .video_modes()
                    .filter(|m| m.size().width == width && m.size().height == height)
                    .max_by_key(|m| m.refresh_rate_millihertz())
            });
            w.set_fullscreen(Some(match mode {
                Some(m) => Fullscreen::Exclusive(m),
                None => Fullscreen::Borderless(None),
            }));
        } else {
            w.set_fullscreen(None);
            if let Some([width, height]) = req.size {
                let _ = w.request_inner_size(winit::dpi::PhysicalSize::new(width, height));
            }
        }
    }

    /// The game stops: its scripts hear it first.
    fn quit_game(&mut self, event_loop: &ActiveEventLoop) {
        self.game.quit();
        self.print_logs();
        event_loop.exit();
    }

    fn print_logs(&mut self) {
        for line in self.game.take_logs() {
            log(line.level, &line.text);
        }
    }

    /// `UMBARA_PLAYER_FPS`: once settled, each frame's scopes kept; after three seconds the
    /// rate and their averages written, and the game ends.
    fn time_frame(&mut self) {
        /// Frames played before timing (the first ones load what the game shows).
        const SETTLE: u64 = 60;
        let Some(t) = &mut self.timing else {
            return;
        };
        if self.frames < SETTLE {
            return;
        }
        let Some(start) = t.start else {
            t.start = Some(Instant::now());
            umbara_assets::profile::set_recording(true);
            return;
        };
        if let Some(f) = umbara_assets::profile::end_frame() {
            t.frames.push(f);
        }
        let secs = start.elapsed().as_secs_f64();
        if secs < 3.0 {
            return;
        }
        let size = self
            .gfx
            .as_ref()
            .map_or([0, 0], |g| [g.config.width, g.config.height]);
        let report = format!(
            "{:.0} frames a second at {}x{} (VSync off)\n{}",
            t.frames.len() as f64 / secs,
            size[0],
            size[1],
            umbara_assets::profile::summary(&t.frames, "Other (waiting for the GPU, the window)")
        );
        if let Err(e) = std::fs::write(&t.path, report) {
            self.error = Some(format!("{}: {e}", t.path.display()));
        }
        umbara_assets::profile::set_recording(false);
        self.timing = None;
        self.quit = true;
    }

    fn frame(&mut self) {
        if self.gfx.is_none() {
            self.take_pending();
        }
        if self.splash.is_some() && self.splash_frame() {
            return;
        }
        self.time_frame();
        // A page can close at any moment, without a word: what scripts saved is kept every
        // few seconds (and when the page is left), not only when the game stops.
        if cfg!(target_arch = "wasm32") && self.frames % 300 == 299 {
            self.keep_saves();
        }
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.1);
        self.last = now;
        // What the frame costs from here to its presenting (Auto frame generation's measure).
        let started = now;
        self.gamepads.poll(&mut self.input);
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor());
        self.game.set_pixels_per_point(scale as f32);
        if let Some(w) = &self.window {
            let size = w.inner_size().to_logical::<f32>(scale);
            self.input.screen = [size.width, size.height];
        }
        if let Some(info) = self.window_info() {
            self.game.set_window(info);
        }
        {
            let _s = umbara_assets::profile::scope("Game: Update");
            self.game.update(dt, &self.input);
        }
        // The gamepads shaking as scripts asked.
        self.gamepads.rumble(&self.game.take_rumbles(), dt);
        self.apply_window_request();
        if self.game.quit_requested() {
            self.quit = true;
        }
        self.apply_cursor();
        // Where it can't be locked, it's kept from the window's edges: back to the middle.
        if self.locked()
            && let Some(w) = &self.window
        {
            let [x, y] = self.centre();
            let _ = w.set_cursor_position(winit::dpi::LogicalPosition::new(x, y));
        }
        if let Some(b) = self.game.changed_bindings()
            && let Some(dir) = &self.settings
            && let Err(e) = umbara_runtime::game::save_bindings(dir, &b)
        {
            eprintln!("umbara_player: the controls couldn't be saved: {e}");
        }
        // What only lasts a frame.
        self.input.pressed.clear();
        self.input.released.clear();
        self.input.mouse_delta = [0.0, 0.0];
        self.input.wheel = 0.0;
        self.input.text.clear();
        self.print_logs();
        // Out of sight: nothing to draw (in the browser the page stops asking instead).
        if self.hidden && cfg!(not(target_arch = "wasm32")) {
            return;
        }
        self.apply_hdr();
        let Some(g) = &mut self.gfx else {
            return;
        };
        // Frame generation: the images between the frame before and this one shown first (not
        // in the browser, which shows one image a frame); as many as the settings say, or for
        // Auto as last chosen (from how long frames take to make).
        let multiplier = if cfg!(target_arch = "wasm32") {
            1
        } else {
            self.fg_multiplier
        };
        let fg = multiplier > 1;
        // VSync as the graphics settings say (scripts may change it), or for frame generation
        // (its images paced by the screen's refresh); off while timing.
        let vsync = (self.game.graphics.vsync || fg) && self.timing.is_none();
        let mode = umbara_render::gpu::present_mode(vsync);
        if g.config.present_mode != mode {
            g.config.present_mode = mode;
            g.surface.configure(&g.device, &g.config);
        }
        let (w, h) = (g.config.width, g.config.height);
        g.renderer.fit(&mut g.target, [w, h]);
        let Some(target) = &mut g.target else {
            return;
        };
        target.set_hdr_headroom(g.hdr.map(|h| h.headroom));
        {
            let _s = umbara_assets::profile::scope("Game: Draw");
            self.game.draw(&mut g.renderer, target, dt);
        }
        self.frames += 1;
        if self.frames == 60
            && let Some(path) = self.shot.take()
        {
            let saved = g
                .renderer
                .read_pixels(target)
                .ok_or_else(|| "the frame couldn't be read".to_owned())
                .and_then(|img| umbara_assets::pak::encode_png(&img))
                .and_then(|png| std::fs::write(&path, png).map_err(|e| e.to_string()));
            if let Err(e) = saved {
                self.error = Some(format!("{}: {e}", path.display()));
            }
            self.quit = true;
        }
        let generated = if fg {
            g.renderer.generate_frames(target, multiplier)
        } else {
            // Not kept: the first frame generated after has none before it.
            target.forget_generated();
            0
        };
        // How long the frame took to make, the CPU's time or the GPU's (the longer): what
        // Auto chooses by.
        let cpu_ms = started.elapsed().as_secs_f32() * 1000.0;
        let gpu_ms = target
            .gpu_ms()
            .map(|ms| ms + target.frame_generation_gpu().0.unwrap_or(0.0));
        let display_hz = self.display.as_ref().map_or(60.0, |(_, (hz, _))| *hz);
        self.fg_multiplier = self.fg_choice.multiplier(
            self.game.graphics.frame_generation,
            display_hz,
            Some(gpu_ms.map_or(cpu_ms, |g| g.max(cpu_ms))),
            dt,
        );
        let _s = umbara_assets::profile::scope("Present & Interface");
        let items = self.game.ui_items([w, h]);
        if g.hdr.is_some() {
            fit_overlay(&mut g.overlay, &g.device, [w, h]);
        }
        // The images made between, the earliest first, then the frame drawn.
        for image in (0..generated).map(Some).chain([None]) {
            match g.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                    let out = frame.texture.create_view(&Default::default());
                    // HDR: the interface drawn apart, then laid over the picture as it's
                    // brightened and encoded for the surface.
                    if let (Some(surface), Some(ov)) = (g.hdr, &g.overlay) {
                        g.renderer.clear_overlay(ov);
                        if !items.is_empty() {
                            let (pak, cache) = self.game.assets();
                            g.ui.paint(
                                &g.device,
                                &g.queue,
                                ov.view(),
                                [w, h],
                                &items,
                                pak,
                                cache,
                                Some(target.texture()),
                            );
                        }
                        g.renderer.present_hdr(
                            Some((target, image)),
                            ov,
                            &out,
                            g.config.format,
                            surface.encoding,
                        );
                        g.queue.present(frame);
                        continue;
                    }
                    match image {
                        Some(i) => {
                            g.renderer
                                .present_generated(target, i, &out, g.config.format);
                        }
                        None => g.renderer.present(target, &out, g.config.format),
                    }
                    if !items.is_empty() {
                        let (pak, cache) = self.game.assets();
                        g.ui.paint(
                            &g.device,
                            &g.queue,
                            &out,
                            [w, h],
                            &items,
                            pak,
                            cache,
                            Some(target.texture()),
                        );
                    }
                    g.queue.present(frame);
                }
                wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                    g.surface.configure(&g.device, &g.config);
                    return;
                }
                _ => {}
            }
        }
        // What the next update reacts to: laid out once a frame, not again.
        self.game.drawn_ui_items(items);
    }

    /// The engine's splash, while it lasts (the game waits, its first scene loading behind
    /// it): whether it's still on.
    fn splash_frame(&mut self) -> bool {
        // The scene loads a little each frame, from the first (before the GPU is ready too).
        self.game.load_step(std::time::Duration::from_millis(8));
        self.apply_hdr();
        let Some(g) = &mut self.gfx else {
            return true;
        };
        let now = Instant::now();
        // A slow frame slows the splash a moment rather than making it jump.
        let dt = (now - self.last).as_secs_f32().min(1.0 / 20.0);
        self.last = now;
        if self.splash_sound.is_none() {
            self.splash_sound = Some(umbara_runtime::splash::play_sound());
        }
        let ready = self.game.loaded();
        let Some(splash) = &mut self.splash else {
            return false;
        };
        splash.step(dt, ready);
        if splash.over() {
            self.splash = None;
            self.game.begin();
            // The game's time starts now, and what was pressed during the splash is forgotten.
            self.last = Instant::now();
            self.input.pressed.clear();
            self.input.released.clear();
            self.input.mouse_delta = [0.0, 0.0];
            self.input.wheel = 0.0;
            self.input.text.clear();
            return false;
        }
        let splash = *splash;
        let size = [g.config.width, g.config.height];
        if g.hdr.is_some() {
            fit_overlay(&mut g.overlay, &g.device, size);
        }
        match g.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                let out = frame.texture.create_view(&Default::default());
                // HDR: drawn apart, then over black at paper white.
                if let (Some(h), Some(ov)) = (g.hdr, &g.overlay) {
                    g.renderer.clear_overlay(ov);
                    g.ui.paint_with(&g.device, &g.queue, ov.view(), size, |p, screen| {
                        splash.paint(p, screen)
                    });
                    g.renderer
                        .present_hdr(None, ov, &out, g.config.format, h.encoding);
                } else {
                    g.ui.paint_with(&g.device, &g.queue, &out, size, |p, screen| {
                        splash.paint(p, screen)
                    });
                }
                g.queue.present(frame);
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                g.surface.configure(&g.device, &g.config);
            }
            _ => {}
        }
        true
    }

    /// Writes what scripts saved and hasn't been written yet.
    fn keep_saves(&mut self) {
        if let Err(e) = self.game.write_saves() {
            log(Level::Warning, &format!("the game couldn't be saved: {e}"));
        }
    }

    /// The pointer as scripts want it: locked (held in the window, hidden) and shown. Out of
    /// focus the window lets it go; it's taken again when the window is back.
    fn apply_cursor(&mut self) {
        let want = if self.focused {
            self.game.cursor()
        } else {
            Cursor::default()
        };
        if want == self.cursor {
            return;
        }
        let Some(w) = &self.window else {
            return;
        };
        let grab = if want.locked {
            // Locked where the platform can (macOS, Wayland, X11), else kept in the window.
            w.set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| w.set_cursor_grab(CursorGrabMode::Confined))
        } else {
            w.set_cursor_grab(CursorGrabMode::None)
        };
        if let Err(e) = grab {
            eprintln!("[warning] the pointer couldn't be locked: {e}");
        }
        w.set_cursor_visible(want.shown());
        self.cursor = want;
    }

    /// Whether the pointer is locked now: as scripts asked, unless the browser let it go
    /// (Esc frees it there; a click locks it again).
    fn locked(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            self.cursor.locked && web::pointer_locked()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.cursor.locked
        }
    }

    /// The middle of the window, in points.
    fn centre(&self) -> [f32; 2] {
        [self.input.screen[0] / 2.0, self.input.screen[1] / 2.0]
    }

    fn key(&mut self, name: &str, down: bool, repeat: bool) {
        if down {
            if !repeat {
                self.input.pressed.insert(name.to_owned());
            }
            self.input.down.insert(name.to_owned());
        } else if self.input.down.remove(name) {
            self.input.released.insert(name.to_owned());
        }
    }
}

/// The interface's own texture for HDR output, `size` (made again when the window's changed).
fn fit_overlay(
    overlay: &mut Option<umbara_render::hdr::Overlay>,
    device: &wgpu::Device,
    size: [u32; 2],
) {
    if overlay.as_ref().is_none_or(|o| o.size() != size) {
        *overlay = Some(umbara_render::hdr::Overlay::new(device, size));
    }
}

/// The GPU and what draws with it, for `surface`: on the adapter that draws to it, at `size`.
async fn make_gfx(
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    size: [u32; 2],
    vsync: bool,
) -> Result<Gfx, String> {
    #[cfg(not(target_arch = "wasm32"))]
    let adapter = {
        let adapters = instance.enumerate_adapters(wgpu::Backends::all()).await;
        umbara_render::gpu::pick_adapter(&adapters, Some(&surface))?
    };
    // The browser has one adapter to give, and says which only when asked.
    #[cfg(target_arch = "wasm32")]
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        })
        .await
        .map_err(|e| format!("This browser can't draw the game (it has no WebGPU): {e}"))?;
    log(
        Level::Info,
        &format!(
            "drawing with {}",
            umbara_render::gpu::describe(&adapter.get_info())
        ),
    );
    // Block-compressed textures (what built games carry), where the GPU reads them.
    let bc = adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
    let mut d = wgpu::DeviceDescriptor {
        required_features: bc,
        // Buffers as big as the editor's: a big scene's realtime light is traced as there.
        required_limits: umbara_render::gpu::limits(&adapter.limits()),
        ..Default::default()
    };
    // Rays by the GPU's ray-tracing hardware where it has it (never in the browser).
    umbara_render::gpu::ask_features(&adapter, &mut d);
    let (device, queue) = adapter
        .request_device(&d)
        .await
        .map_err(|e| e.to_string())?;
    let lost = Arc::new(std::sync::Mutex::new(None));
    let said = lost.clone();
    device.set_device_lost_callback(move |reason, message| {
        // Destroyed: dropped as the game ends.
        if reason != wgpu::DeviceLostReason::Destroyed
            && let Ok(mut l) = said.lock()
        {
            *l = Some(message);
        }
    });
    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(wgpu::TextureFormat::is_srgb)
        .or_else(|| caps.formats.first().copied())
        .ok_or("the window can't be drawn to")?;
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size[0].max(1),
        height: size[1].max(1),
        present_mode: umbara_render::gpu::present_mode(vsync),
        desired_maximum_frame_latency: 2,
        alpha_mode: caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Auto),
        view_formats: Vec::new(),
        color_space: wgpu::SurfaceColorSpace::Auto,
    };
    surface.configure(&device, &config);
    let renderer = Renderer::new(&device, &queue);
    let ui = umbara_runtime::ui::UiPainter::new(&device, config.format);
    Ok(Gfx {
        surface,
        device,
        queue,
        sdr_format: config.format,
        config,
        renderer,
        target: None,
        ui,
        adapter,
        hdr: None,
        overlay: None,
        hdr_asked: None,
        hdr_supported: false,
        lost,
    })
}

/// A line for whoever runs the game: the console (stderr, or the browser's).
fn log(level: Level, text: &str) {
    #[cfg(target_arch = "wasm32")]
    web::log(level, text);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let level = match level {
            Level::Info => "info",
            Level::Warning => "warning",
            Level::Error => "error",
        };
        eprintln!("[{level}] {text}");
    }
}

impl ApplicationHandler for Player {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.guarded(event_loop, |p, l| p.on_resumed(l));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        self.guarded(event_loop, |p, l| p.on_window_event(l, id, event));
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, id: DeviceId, event: DeviceEvent) {
        self.guarded(event_loop, |p, _| p.on_device_event(id, event));
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.guarded(event_loop, |p, l| p.on_about_to_wait(l));
    }
}

/// What a panic said (its message and where), kept by the hook [`run`] sets for [`guarded`]'s
/// report: a panic's payload alone has no place.
///
/// [`guarded`]: Player::guarded
static PANICKED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

impl Player {
    /// Runs one of the window's events; a panic in it (the game's, the engine's, a GPU error
    /// wgpu raises) stops the game as an error does: said in its error file, what scripts
    /// saved written. The game closed without a word and lost them.
    fn guarded(
        &mut self,
        event_loop: &ActiveEventLoop,
        f: impl FnOnce(&mut Player, &ActiveEventLoop),
    ) {
        // Stopped by a panic or the GPU: nothing more of the game runs (it may be half way
        // through a frame), only the window closes.
        if self.stopped {
            event_loop.exit();
            return;
        }
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self, event_loop)));
        if let Err(payload) = ran {
            let said = PANICKED.lock().ok().and_then(|mut p| p.take());
            let why = said
                .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "an error it couldn't recover from".to_owned());
            self.fail(format!("The game stopped: {why}"));
            self.stopped = true;
            event_loop.exit();
        }
        // The GPU gone (its driver reset, the device unplugged): nothing more can be drawn.
        if let Some(lost) = self
            .gfx
            .as_ref()
            .and_then(|g| g.lost.lock().ok().and_then(|mut l| l.take()))
        {
            self.fail(format!("The graphics device was lost: {lost}"));
            self.stopped = true;
            event_loop.exit();
        }
    }

    fn on_resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none()
            && let Err(e) = self.start(event_loop)
        {
            self.fail(e);
            event_loop.exit();
        }
    }

    fn on_window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor());
        match event {
            WindowEvent::CloseRequested => self.quit_game(event_loop),
            WindowEvent::Resized(size) => {
                // Minimized, the window has no size.
                let hidden = size.width == 0 || size.height == 0;
                if hidden != self.hidden {
                    self.hidden = hidden;
                    self.game
                        .app_event(umbara_script::app::AppEvent::Pause(hidden));
                }
                self.resize(size.width, size.height);
            }
            WindowEvent::Occluded(hidden) if hidden != self.hidden => {
                self.hidden = hidden;
                // A page out of sight may be closed next.
                if hidden && cfg!(target_arch = "wasm32") {
                    self.keep_saves();
                }
                self.game
                    .app_event(umbara_script::app::AppEvent::Pause(hidden));
            }
            WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.display_changed = true;
            }
            WindowEvent::RedrawRequested => self.frame(),
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key
                    && let Some(name) = keys::name(code)
                {
                    self.key(name, event.state == ElementState::Pressed, event.repeat);
                }
                // Text for the interface's input fields (Backspace and Enter are keys).
                if event.state == ElementState::Pressed
                    && let Some(text) = &event.text
                {
                    self.input
                        .text
                        .extend(text.chars().filter(|c| !c.is_control()));
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                for (name, on) in [
                    ("shift", s.shift_key()),
                    ("ctrl", s.control_key()),
                    ("alt", s.alt_key()),
                ] {
                    self.key(name, on, self.input.down.contains(name));
                }
            }
            // Locked, the pointer stays in the middle and the mouse's own motion moves.
            WindowEvent::CursorMoved { .. } if self.locked() => {
                self.input.mouse = self.centre();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let p = position.to_logical::<f32>(scale);
                pointer_moved(&mut self.input, [p.x, p.y], self.pointer_known);
                self.pointer_known = true;
            }
            WindowEvent::CursorLeft { .. } => self.pointer_known = false,
            WindowEvent::MouseWheel { delta, .. } => {
                self.input.wheel += match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 50.0,
                };
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let i = match button {
                    MouseButton::Left => 0,
                    MouseButton::Right => 1,
                    MouseButton::Middle => 2,
                    _ => return,
                };
                let down = state == ElementState::Pressed;
                // Browsers lock the pointer only when the player clicks (and free it on Esc):
                // a locked pointer is asked for again then.
                #[cfg(target_arch = "wasm32")]
                if down
                    && self.cursor.locked
                    && !web::pointer_locked()
                    && let Some(w) = &self.window
                {
                    let _ = w.set_cursor_grab(CursorGrabMode::Locked);
                }
                self.input.buttons[i] = down;
                let name = format!("mouse{i}");
                if down {
                    self.input.pressed.insert(name);
                } else {
                    self.input.released.insert(name);
                }
            }
            WindowEvent::Focused(false) => {
                if cfg!(target_arch = "wasm32") {
                    self.keep_saves();
                }
                // Keys released while away would stay down: let go of now. A button of the
                // interface held isn't clicked by it.
                let_go(&mut self.input);
                self.game.ui.pressed = None;
                self.focused = false;
                self.apply_cursor();
                self.game
                    .app_event(umbara_script::app::AppEvent::Focus(false));
            }
            WindowEvent::Focused(true) => {
                self.focused = true;
                self.game
                    .app_event(umbara_script::app::AppEvent::Focus(true));
            }
            _ => {}
        }
    }

    fn on_device_event(&mut self, _: DeviceId, event: DeviceEvent) {
        // The mouse's own motion: what moves things while the pointer is locked.
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event
            && self.locked()
            && self.focused
        {
            let scale = self.window.as_ref().map_or(1.0, |w| w.scale_factor());
            self.input.mouse_delta[0] += (dx / scale) as f32;
            self.input.mouse_delta[1] -= (dy / scale) as f32;
        }
    }

    fn on_about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.quit {
            self.quit_game(event_loop);
            return;
        }
        // Hidden until its first frame is drawn (a hidden window may not be asked to redraw:
        // that frame is drawn here).
        if !self.shown && self.gfx.is_some() {
            self.frame();
            self.shown = true;
            if let Some(w) = &self.window {
                w.set_visible(true);
            }
        }
        // Out of sight (minimized): the game goes on at a few frames a second, not drawn (a
        // hidden window isn't asked to redraw everywhere: its frames are run from here).
        if self.hidden && cfg!(not(target_arch = "wasm32")) {
            let due = self.last + std::time::Duration::from_secs_f64(1.0 / HIDDEN_FPS);
            if Instant::now() >= due {
                self.frame();
            }
            event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                self.last + std::time::Duration::from_secs_f64(1.0 / HIDDEN_FPS),
            ));
            return;
        }
        // The frame rate scripts asked for: wait until the next frame is due (not while
        // timing frames).
        if self.timing.is_none()
            && let Some(fps) = self.game.target_fps()
        {
            let due = self.last + std::time::Duration::from_secs_f64(1.0 / fps.max(1.0));
            if Instant::now() < due {
                event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(due));
                return;
            }
        }
        // In the browser a redraw is the page's next animation frame: waiting for it keeps the
        // game in step with the display.
        let flow = if cfg!(target_arch = "wasm32") {
            winit::event_loop::ControlFlow::Wait
        } else {
            winit::event_loop::ControlFlow::Poll
        };
        event_loop.set_control_flow(flow);
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, kept_for, let_go, pointer_moved};

    /// The pointer's first move in the window only tells where it is; then it moves by as far
    /// as it went.
    #[test]
    fn the_pointer_moves_from_where_it_was_known() {
        let mut input = Input::default();
        pointer_moved(&mut input, [500.0, 300.0], false);
        assert_eq!(input.mouse, [500.0, 300.0]);
        assert_eq!(input.mouse_delta, [0.0, 0.0], "no jump from the corner");
        pointer_moved(&mut input, [510.0, 290.0], true);
        assert_eq!(input.mouse_delta, [10.0, 10.0], "up is positive");
    }

    /// Losing the focus lets go of what's held, each released (not only no longer down).
    #[test]
    fn losing_the_focus_releases_what_is_held() {
        let mut input = Input::default();
        input.down.insert("space".into());
        input.buttons[1] = true;
        let_go(&mut input);
        assert!(input.down.is_empty());
        assert_eq!(input.buttons, [false; 3]);
        assert!(input.released.contains("space"));
        assert!(input.released.contains("mouse1"));
        assert!(!input.released.contains("mouse0"));
    }

    /// A value is made once for its key, and again only when the key changes.
    #[test]
    fn values_are_kept_while_their_key_stays() {
        let mut slot = None;
        let mut made = 0;
        for key in [1, 1, 1, 2, 2, 1] {
            let v = *kept_for(&mut slot, key, || {
                made += 1;
                key * 10
            });
            assert_eq!(v, key * 10);
        }
        assert_eq!(made, 3, "for 1, for 2, for 1 again");
    }
}
