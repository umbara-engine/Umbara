//! `App`, and the window's side of `Screen`: what scripts ask of the host (to quit, a frame
//! rate, full screen, a resolution) and what the host tells them (the platform, the game's
//! version, the window, whether it has focus).

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, Table, Value};

/// What the game is and where it runs, as the host says.
#[derive(Clone, Debug, PartialEq)]
pub struct AppInfo {
    /// Playing in the editor (not a built game).
    pub editor: bool,
    pub name: String,
    pub version: String,
    /// The player's language, as the system has it ("es-ES", "en-US"…).
    pub language: String,
}

impl Default for AppInfo {
    fn default() -> Self {
        AppInfo {
            editor: false,
            name: String::new(),
            version: String::new(),
            language: "en".to_owned(),
        }
    }
}

/// A screen size the display can show, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
    /// Times a second.
    pub refresh_rate: f32,
}

/// The window as the host has it.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub fullscreen: bool,
    /// In pixels.
    pub size: [u32; 2],
    /// Pixels per point (the system's scale).
    pub scale: f32,
    pub refresh_rate: f32,
    /// What its display can show, largest first.
    pub resolutions: Vec<Resolution>,
    /// The window can show HDR (`Graphics.hdr_supported`): its display is in HDR, or it could
    /// be drawn in HDR there (never in the editor).
    pub hdr: bool,
}

impl Default for WindowInfo {
    fn default() -> Self {
        WindowInfo {
            fullscreen: false,
            size: [0, 0],
            scale: 1.0,
            refresh_rate: 60.0,
            resolutions: Vec::new(),
            hdr: false,
        }
    }
}

/// What scripts asked of the window since the host last looked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowRequest {
    pub fullscreen: Option<bool>,
    /// In pixels.
    pub size: Option<[u32; 2]>,
}

/// What happened to the game's window, for scripts' `on_application_focus` and
/// `on_application_pause`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppEvent {
    Focus(bool),
    /// Minimized (or otherwise out of sight), or back.
    Pause(bool),
}

/// The application's state, moved from scene to scene with the runtime.
#[derive(Clone, Debug, PartialEq)]
pub struct AppState {
    pub info: AppInfo,
    pub window: WindowInfo,
    pub request: WindowRequest,
    /// `App.quit()` was called.
    pub quit: bool,
    /// Frames a second the game asks for; 0: as many as it can (or as VSync allows).
    pub target_fps: f64,
    pub focused: bool,
    pub paused: bool,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            info: AppInfo::default(),
            window: WindowInfo::default(),
            request: WindowRequest::default(),
            quit: false,
            target_fps: 0.0,
            focused: true,
            paused: false,
        }
    }
}

pub(crate) type Shared = Rc<RefCell<AppState>>;

/// The platform's name as scripts see it: "windows", "linux", "macos", or "web" in a browser.
pub fn platform() -> &'static str {
    if cfg!(target_arch = "wasm32") {
        "web"
    } else {
        std::env::consts::OS
    }
}

fn resolution_table(lua: &Lua, r: Resolution) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("width", r.width)?;
    t.set("height", r.height)?;
    t.set("refresh_rate", r.refresh_rate)?;
    Ok(t)
}

/// The engine functions behind `App` and `Screen`'s window.
pub(crate) fn register(lua: &Lua, engine: &Table, app: Shared) -> mlua::Result<()> {
    let a = app.clone();
    engine.set(
        "app_get",
        lua.create_function(move |lua, key: String| {
            let s = a.borrow();
            Ok(match key.as_str() {
                "platform" => Value::String(lua.create_string(platform())?),
                "is_editor" => Value::Boolean(s.info.editor),
                "name" => Value::String(lua.create_string(&s.info.name)?),
                "version" => Value::String(lua.create_string(&s.info.version)?),
                "language" => Value::String(lua.create_string(&s.info.language)?),
                "target_fps" => Value::Number(s.target_fps),
                "focused" => Value::Boolean(s.focused),
                "paused" => Value::Boolean(s.paused),
                _ => Value::Nil,
            })
        })?,
    )?;
    let a = app.clone();
    engine.set(
        "app_quit",
        lua.create_function(move |_, ()| {
            a.borrow_mut().quit = true;
            Ok(())
        })?,
    )?;
    let a = app.clone();
    engine.set(
        "app_set_fps",
        lua.create_function(move |_, fps: f64| {
            a.borrow_mut().target_fps = if fps.is_finite() { fps.max(0.0) } else { 0.0 };
            Ok(())
        })?,
    )?;
    let a = app.clone();
    engine.set(
        "window_get",
        lua.create_function(move |lua, key: String| {
            let s = a.borrow();
            let w = &s.window;
            // What was asked shows at once, before the host does it.
            Ok(match key.as_str() {
                "fullscreen" => Value::Boolean(s.request.fullscreen.unwrap_or(w.fullscreen)),
                "resolution" => {
                    let [width, height] = s.request.size.unwrap_or(w.size);
                    Value::Table(resolution_table(
                        lua,
                        Resolution {
                            width,
                            height,
                            refresh_rate: w.refresh_rate,
                        },
                    )?)
                }
                "resolutions" => {
                    let t = lua.create_table()?;
                    for r in &w.resolutions {
                        t.push(resolution_table(lua, *r)?)?;
                    }
                    Value::Table(t)
                }
                "dpi_scale" => Value::Number(f64::from(w.scale)),
                "refresh_rate" => Value::Number(f64::from(w.refresh_rate)),
                "hdr" => Value::Boolean(w.hdr),
                _ => Value::Nil,
            })
        })?,
    )?;
    let a = app;
    engine.set(
        "window_set",
        lua.create_function(
            move |_, (fullscreen, width, height): (Option<bool>, Option<f64>, Option<f64>)| {
                let mut s = a.borrow_mut();
                if let Some(f) = fullscreen {
                    s.request.fullscreen = Some(f);
                }
                if let (Some(w), Some(h)) = (width, height) {
                    s.request.size =
                        Some([w.clamp(64.0, 16384.0) as u32, h.clamp(64.0, 16384.0) as u32]);
                }
                Ok(())
            },
        )?,
    )?;
    Ok(())
}
