//! Luau scripting: the runtime that runs a scene's scripts while the game plays.
//!
//! A script is a Luau module returning a table, the class of a game script:
//!
//! ```luau
//! local Rotator = GameScript()
//! Rotator.speed = 90 -- shown in the inspector
//!
//! function Rotator:update(dt)
//!     self.transform:rotate(vector.create(0, self.speed * dt, 0))
//! end
//!
//! return Rotator
//! ```
//!
//! Each script on an entity gets an instance: the script's table underneath, the fields set in
//! the inspector on top, plus `self.entity` and `self.transform`. The functions a script can
//! have, in the order they are called each frame: `init` (once, when its entity is first
//! active), `on_enable` / `on_disable`, `start` (before the first update), `physics_update(dt)`
//! (at a fixed rate, 50 per second unless `Time.fixed_dt` says otherwise), `update(dt)`, then
//! coroutines, `post_update(dt)`, and `on_destroy` when its entity is destroyed (at the end of
//! the frame). Scripts see `Time`, `Input`, `Log`, `Scene`, `print`, `wait` and
//! `wait_frames`, and nothing of the machine: no files, network or processes (Luau's
//! sandbox).
//!
//! In the editor scripts are read from their files (and reloaded when they change); a built
//! game has them compiled to Luau bytecode ([`compile`]) in its pak.

pub mod actions;
mod animation;
pub mod app;
mod bindings;
pub mod curves;
use graph::GRAPH_HEIGHT;
pub use graph::{Graph, GraphLine, ScriptPreview};
mod debug;
pub mod debugger;
mod graph;
pub mod scenes;
pub mod ui;
pub mod visual;
pub use debug::DebugLine;
pub use debugger::Debugger;
pub use scenes::{LoadOp, SceneRequest};
#[cfg(test)]
mod api_tests;
#[cfg(test)]
mod contract;
pub mod data;
#[cfg(test)]
mod docs_examples;
pub mod input;
pub mod maths;
pub mod modules;
pub mod navigation;
pub mod net;
pub mod page;
mod procedural;
mod quat;
#[cfg(test)]
mod runtime_tests;
pub mod save;
pub mod wasm;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use web_time::Instant;

use glam::{EulerRot, Quat, Vec3};
use mlua::{Function, Lua, Table, Value, VmState};
use umbara_scene::components::{Color, EntityId, ScriptValue, Scripts, Transform};
use umbara_scene::prefab::Prefab;
use umbara_scene::settings::{
    FrameGeneration, GraphicsSettings, HdrOutput, ShadowFiltering, ShadowQuality, TextureQuality,
    Upscaler,
};
use umbara_scene::{Entity, Scene, SceneData};

pub use actions::{
    ActionKind, ActionMap, ActionsState, Binding, DeadZones, EventPhase, InputAction, InputActions,
    InputEvent, Interaction, Processor, Source,
};
pub use input::{GamepadState, Input, Phase, Rumble, display_name};

/// The type definitions of the script API for luau-lsp (autocompletion and type checks in
/// an external editor).
pub const DEFINITIONS: &str = include_str!("umbara.d.luau");

const PRELUDE: &str = include_str!("prelude.luau");
/// A frame's scripts may run this long before they are stopped (an endless loop, say).
const BUDGET: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub level: Level,
    pub text: String,
}

/// What the game wants of the pointer: locked (held in the middle and hidden, the mouse only
/// moving), and shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub locked: bool,
    pub visible: bool,
}

impl Default for Cursor {
    fn default() -> Self {
        Cursor {
            locked: false,
            visible: true,
        }
    }
}

impl Cursor {
    /// Whether the pointer shows: a locked one doesn't.
    pub fn shown(self) -> bool {
        self.visible && !self.locked
    }
}

/// How game time runs: its speed and the fixed step (scripts set both).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    pub time_scale: f64,
    pub fixed_dt: f64,
}

impl Default for Clock {
    fn default() -> Self {
        Clock {
            time_scale: 1.0,
            fixed_dt: 1.0 / 50.0,
        }
    }
}

/// A script's code, Luau source or bytecode, and the name errors call it by.
#[derive(Clone, Debug)]
pub struct ScriptCode {
    /// Its path in the project, as errors show it: `Scripts/Rotator.luau`.
    pub name: String,
    pub code: Vec<u8>,
    /// Its file, when it has one: scripts with a file are reloaded when it changes.
    pub file: Option<PathBuf>,
}

impl ScriptCode {
    /// A script file, named by its path from `root`.
    pub fn read(path: &Path, root: &Path) -> Result<ScriptCode, String> {
        let code = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // A visual script: its Luau.
        let code = visual::source_of(path, code)
            .map_err(|e| format!("{}: {e}", chunk_name(path, root)))?;
        Ok(ScriptCode {
            name: chunk_name(path, root),
            code,
            file: Some(path.to_owned()),
        })
    }
}

fn chunk_name(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

/// Where scripts come from, by GUID, and the prefabs `Scene.instantiate` can make.
pub trait ScriptSource {
    fn script(&self, guid: &str) -> Result<ScriptCode, String>;

    /// The prefab `guid`, if it is one.
    fn prefab(&self, _guid: &str) -> Option<SceneData> {
        None
    }

    /// The data files (JSON, CSV, text) scripts can read with `Data`.
    fn data_files(&self) -> Vec<data::DataFile> {
        Vec::new()
    }

    /// The post-processing profiles, by GUID: what a volume's effects read as before scripts
    /// change them (`volume.bloom.intensity`).
    fn post_profiles(&self) -> Vec<(String, umbara_scene::components::PostProfile)> {
        Vec::new()
    }

    /// The scripts `require` can find (named by their path under Assets/, as `script` names
    /// them).
    fn modules(&self) -> Vec<ScriptCode> {
        Vec::new()
    }

    /// Every script of the game, by GUID: what `add_component` can add by name, though no
    /// entity of the scene has it yet.
    fn scripts(&self) -> Vec<(String, ScriptCode)> {
        Vec::new()
    }

    /// The project's Assets folder, where scripts save what they made (`Model.save`,
    /// `texture:save`): the editor's and the command line's. None in a built game.
    fn assets_folder(&self) -> Option<PathBuf> {
        None
    }
}

impl<F: Fn(&str) -> Result<ScriptCode, String>> ScriptSource for F {
    fn script(&self, guid: &str) -> Result<ScriptCode, String> {
        self(guid)
    }
}

/// What kind of value a script field holds, and so how the inspector edits it.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Number,
    Bool,
    Text,
    Vector,
    Color,
    /// An entity of the scene, with these components or scripts (by name: `Rigidbody`,
    /// `Car`), when any are named: the inspector offers only those.
    Entity(Vec<String>),
    /// An asset of this kind (`prefab`, `texture`).
    Asset(String),
    /// One of these names.
    Enum(Vec<String>),
    List(Box<FieldKind>),
    Curve,
    Gradient,
    /// Layers, as a mask (a number).
    LayerMask,
    /// Not a value: a graph the Inspector draws from the other fields (`Graph(draw)`), this
    /// many pixels tall. [`ScriptPreview::graph`] draws it.
    Graph(f32),
}

/// A field a script shows in the inspector, and how (a range, a header,
/// a tooltip).
#[derive(Clone, Debug, PartialEq)]
pub struct FieldInfo {
    pub name: String,
    pub kind: FieldKind,
    pub default: ScriptValue,
    pub range: Option<(f64, f64)>,
    /// Whole numbers only (`Field(3, { integer = true })`): the Inspector steps by one and
    /// the game reads them rounded.
    pub integer: bool,
    pub header: Option<String>,
    pub tooltip: Option<String>,
    /// What's drawn above it besides its header.
    pub decor: FieldDecor,
    /// The fold it's in: fields one after another with the same group share one.
    pub group: Option<String>,
}

/// What the Inspector draws above a field: room, a line, an image, a note.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldDecor {
    /// Pixels of room.
    pub space: f32,
    pub separator: bool,
    /// A picture: its path under `Assets/`, and how tall it's shown (pixels).
    pub image: Option<String>,
    pub image_height: f32,
    /// A note: what the field is for, how to use it.
    pub note: Option<String>,
}

impl FieldKind {
    /// What a field of this kind holds before it's set.
    pub fn empty(&self) -> ScriptValue {
        match self {
            FieldKind::Number => ScriptValue::Number(0.0),
            FieldKind::Bool => ScriptValue::Bool(false),
            FieldKind::Text | FieldKind::Enum(_) => ScriptValue::Text(String::new()),
            FieldKind::Vector => ScriptValue::Vector(Vec3::ZERO),
            FieldKind::Color => ScriptValue::Color(Color::WHITE),
            FieldKind::Entity(_) => ScriptValue::Entity(None),
            FieldKind::Asset(_) => ScriptValue::Asset(String::new()),
            FieldKind::List(_) => ScriptValue::List(Vec::new()),
            FieldKind::Curve => ScriptValue::Curve(umbara_scene::curves::Curve::linear(0.0, 1.0)),
            FieldKind::Gradient => ScriptValue::Gradient(umbara_scene::curves::Gradient::between(
                Color::WHITE,
                Color::WHITE,
            )),
            FieldKind::LayerMask => ScriptValue::Number(f64::from(u32::MAX)),
            // Never kept: nothing to hold.
            FieldKind::Graph(_) => ScriptValue::Bool(false),
        }
    }
}

/// The engine's own globals (`Field`, `Input`, `GameScript`…), as its definitions declare them.
pub fn engine_globals() -> Vec<&'static str> {
    DEFINITIONS
        .lines()
        .filter_map(|l| l.strip_prefix("declare "))
        .filter(|l| !l.starts_with("extern ") && !l.starts_with("class "))
        .map(|l| l.strip_prefix("function ").unwrap_or(l))
        .filter_map(|l| {
            let end = l
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(l.len());
            (end > 0).then(|| &l[..end])
        })
        .collect()
}

/// The locals a script declares with an engine global's name (`local Field = GameScript()`):
/// in it, that name is no longer the engine's (`Field(3)` calls the class). Each with its
/// line (from 1). Comments and strings aren't read as code.
pub fn shadowed_globals(source: &str) -> Vec<(usize, String)> {
    let globals = engine_globals();
    let mut out = Vec::new();
    let mut block_comment = false;
    for (i, raw) in source.lines().enumerate() {
        // Its strings blanked ("local Field" in a message isn't a local).
        let mut quote = None;
        let plain: String = raw
            .chars()
            .map(|c| match quote {
                Some(q) => {
                    if c == q {
                        quote = None;
                    }
                    ' '
                }
                None if c == '"' || c == '\'' || c == '`' => {
                    quote = Some(c);
                    ' '
                }
                None => c,
            })
            .collect();
        let mut line = plain.as_str();
        if block_comment {
            match line.find("]]") {
                Some(k) => {
                    line = &line[k + 2..];
                    block_comment = false;
                }
                None => continue,
            }
        }
        if let Some(k) = line.find("--") {
            block_comment = line[k..].starts_with("--[[") && !line[k..].contains("]]");
            line = &line[..k];
        }
        let words: Vec<&str> = line
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ','))
            .filter(|w| !w.is_empty())
            .collect();
        let mut k = 0;
        while k < words.len() {
            if words[k] != "local" {
                k += 1;
                continue;
            }
            k += 1;
            if words.get(k) == Some(&"function") {
                k += 1;
            }
            // `local a, b, c`: the names up to the first that isn't followed by a comma.
            while let Some(w) = words.get(k) {
                let more = w.ends_with(',') || words.get(k + 1) == Some(&",");
                for name in w.split(',').filter(|n| !n.is_empty()) {
                    if globals.contains(&name) && !out.iter().any(|(_, n)| n == name) {
                        out.push((i + 1, name.to_owned()));
                    }
                }
                k += 1;
                if !more {
                    break;
                }
            }
        }
    }
    out
}

/// Luau source compiled to bytecode, for a build: syntax errors show when building rather than
/// in the game, and the game loads scripts without parsing them. A WebAssembly module is
/// checked and kept as it is.
pub fn compile(source: &[u8], name: &str) -> Result<Vec<u8>, String> {
    // A WebAssembly module: checked, and carried as it is.
    if wasm::is_module(source) {
        wasm::check(source, name)?;
        return Ok(source.to_vec());
    }
    compiler()
        .compile(source)
        .map_err(|e| format!("{name}: {e}"))
}

/// The maths whose C library results differ from platform to platform: Luau mustn't compile
/// them as builtins (calls straight into C), so the portable versions `math` holds run
/// (see [`portable_math`]).
const PORTABLE_BUILTINS: [&str; 15] = [
    "math.sin",
    "math.cos",
    "math.tan",
    "math.asin",
    "math.acos",
    "math.atan",
    "math.atan2",
    "math.exp",
    "math.log",
    "math.log10",
    "math.pow",
    "math.sinh",
    "math.cosh",
    "math.tanh",
    "vector.angle",
];

/// How scripts are compiled (in the editor and for builds alike).
fn compiler() -> mlua::chunk::Compiler {
    mlua::chunk::Compiler::new()
        .set_optimization_level(2)
        .set_disabled_builtins(PORTABLE_BUILTINS)
}

struct Class {
    table: Table,
    name: String,
    file: Option<PathBuf>,
    modified: Option<SystemTime>,
}

struct Instance {
    entity: EntityId,
    /// Which of the entity's scripts it is.
    slot: usize,
    guid: String,
    table: Table,
    /// Its class (the table its metatable reads), when known: callbacks are looked up there.
    class: Option<Table>,
    /// `init` ran.
    awoken: bool,
    /// `on_enable` ran, and `on_disable` hasn't since.
    enabled: bool,
    started: bool,
    /// Stopped after an error, which is reported once.
    failed: bool,
}

pub struct Runtime {
    lua: Lua,
    /// Run with a debugger (`new_debugged`).
    debugging: bool,
    engine: Table,
    /// Where the engine's functions find the frame running.
    frame_slot: bindings::FrameSlot,
    api: Table,
    classes: HashMap<String, Result<Class, String>>,
    instances: Vec<Instance>,
    /// The prefabs the scripts can instantiate (those their fields point at).
    prefabs: HashMap<String, Prefab>,
    /// Scenes scripts asked for, and the loads going on (`Scene.load`, `load_async`…).
    scenes: scenes::Shared,
    /// Leaving the scene: the frame running is only for these entities' `on_disable` and
    /// `on_destroy`.
    leaving: Option<std::collections::HashSet<EntityId>>,
    /// Entities `destroy` was called on, and from when (game time).
    destroy: RefCell<Vec<(EntityId, f64)>>,
    clock: RefCell<Clock>,
    /// Game time not yet run by `physics_update`.
    fixed_left: f64,
    /// Deterministic: game time not yet run in steps, and the input that came since the last
    /// step (its presses kept for the next).
    lockstep_left: f64,
    lockstep_input: Option<Input>,
    unscaled_time: f64,
    /// The project's input actions, run each frame.
    actions: RefCell<ActionsState>,
    logs: Rc<RefCell<Vec<LogLine>>>,
    deadline: Rc<RefCell<Instant>>,
    time: f64,
    frame: u64,
    /// The scene's physics, stepped with `physics_update`.
    physics: RefCell<umbara_physics::Physics>,
    /// The graphics settings the host gave (`Graphics` changes them).
    graphics_base: GraphicsSettings,
    /// What scripts ask of the audio engine, and what it says plays.
    audio: RefCell<AudioState>,
    /// Gamepads' vibrations scripts asked for, for the host.
    rumbles: RefCell<Vec<Rumble>>,
    /// The mistakes said once already (an action or key by a name there's none of).
    warned: RefCell<std::collections::HashSet<String>>,
    /// The project's post-processing profiles, for volumes' effects.
    post: PostProfiles,
    /// What happened to UI elements since the last frame: their scripts hear it in the next
    /// update (`on_click`, `on_value_changed`, `on_submit`).
    ui_events: Vec<(EntityId, &'static str, UiArg)>,
    /// Animation components' playheads and clips.
    anims: RefCell<animation::Animations>,
    /// The scene's navmesh and its agents.
    nav: RefCell<navigation::Navigation>,
    /// What `Save` reads and writes; the host moves it from scene to scene.
    saves: Rc<RefCell<save::Saves>>,
    /// `Http` and `Net`: requests and connections, and where they go.
    net: net::Shared,
    /// `Page`: messages to and from the web page the game runs in (none elsewhere).
    page: page::Shared,
    /// Meshes and textures scripts made (`Mesh.create`, `Texture.create`).
    made: procedural::Shared,
    /// `App` and the window: what scripts asked of the host, what it told them.
    app: app::Shared,
    /// What happened to the application since the last frame, for every script
    /// (`on_application_focus`, `on_application_pause`).
    app_events: Vec<app::AppEvent>,
    /// The game is stopping: the frame running is only for `on_application_quit`.
    quitting: bool,
    /// Lines scripts drew (`Debug`), for the editor to show.
    debug: debug::Shared,
    /// The interface's focus and pointer (`UI`).
    ui_view: ui::Shared,
    /// WebAssembly modules in scripts' slots, and their instances.
    wasm: wasm::Modules,
    /// The scripts `require` finds.
    modules: ModuleSet,
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if self.debugging {
            debugger::forget(&self.lua);
        }
    }
}

/// What an Animator is doing as the game plays ([`Runtime::animator_live`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveAnimator {
    /// Its controller's GUID.
    pub controller: String,
    /// Layer by layer, the base one first.
    pub layers: Vec<LiveLayer>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveLayer {
    pub state: String,
    /// The state it fades from, while it does.
    pub from: Option<String>,
    /// How far through its state it is (0 to 1; round again each loop).
    pub progress: f32,
}

/// What a UI element's callback receives.
#[derive(Clone, Debug, PartialEq)]
pub enum UiArg {
    None,
    Bool(bool),
    Number(f64),
    Text(String),
    /// Where the pointer is (screen pixels) and how far it moved (the element's reference
    /// pixels).
    Pointer {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
}

/// Scripts' side of audio: the commands they queue for the host, what the host says is
/// playing, and the game's volume (`Audio.volume`).
#[derive(Debug)]
pub(crate) struct AudioState {
    pub commands: Vec<umbara_scene::audio::AudioCommand>,
    pub playing: std::collections::HashSet<EntityId>,
    pub volume: f32,
    /// The buses' volumes as scripts set them.
    pub buses: HashMap<umbara_scene::components::AudioBus, f64>,
    /// Where each playing source is in its clip, and the clip's length (seconds).
    pub times: HashMap<EntityId, (f64, f64)>,
}

impl Default for AudioState {
    fn default() -> Self {
        AudioState {
            commands: Vec::new(),
            playing: std::collections::HashSet::new(),
            volume: 1.0,
            buses: HashMap::new(),
            times: HashMap::new(),
        }
    }
}

/// A vector, or a colour made at run time (`Color(1, 0, 0)`: a field's declaration holding
/// one), as the vector it holds.
fn vec3(v: &Value) -> Option<Vec3> {
    match v {
        Value::Vector(v) => Some(Vec3::new(v.x(), v.y(), v.z())),
        Value::Table(t) if t.raw_get::<bool>("__field").unwrap_or(false) => {
            match t.raw_get::<Value>("default").ok()? {
                Value::Vector(v) => Some(Vec3::new(v.x(), v.y(), v.z())),
                _ => None,
            }
        }
        _ => None,
    }
}

fn to_lua_vec(v: Vec3) -> Value {
    Value::Vector(mlua::Vector::new(v.x, v.y, v.z))
}

fn euler_degrees(q: Quat) -> Vec3 {
    let (y, x, z) = q.to_euler(EulerRot::YXZ);
    Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI)
}

fn from_euler_degrees(e: Vec3) -> Quat {
    let r = e * (std::f32::consts::PI / 180.0);
    Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)
}

fn value_to_lua(lua: &Lua, api: &Table, v: &ScriptValue) -> mlua::Result<Value> {
    Ok(match v {
        ScriptValue::Number(n) => Value::Number(*n),
        ScriptValue::Bool(b) => Value::Boolean(*b),
        ScriptValue::Text(s) => Value::String(lua.create_string(s)?),
        ScriptValue::Vector(v) => to_lua_vec(*v),
        ScriptValue::Color(c) => to_lua_vec(Vec3::new(c.r, c.g, c.b)),
        ScriptValue::Entity(Some(id)) => api
            .get::<Function>("entity_ref")?
            .call::<Value>(id.0 as f64)?,
        ScriptValue::Entity(None) => Value::Nil,
        ScriptValue::Asset(g) if g.is_empty() => Value::Nil,
        ScriptValue::Asset(g) => api
            .get::<Function>("asset_ref")?
            .call::<Value>(g.as_str())?,
        ScriptValue::List(items) => {
            let t = lua.create_table()?;
            for (i, item) in items.iter().enumerate() {
                t.set(i + 1, value_to_lua(lua, api, item)?)?;
            }
            Value::Table(t)
        }
        ScriptValue::Curve(c) => Value::UserData(lua.create_userdata(curves::LuaCurve(c.clone()))?),
        ScriptValue::Gradient(g) => {
            Value::UserData(lua.create_userdata(curves::LuaGradient(g.clone()))?)
        }
    })
}

/// A field's value as an instance has it now, as the field's kind keeps it (what the Inspector
/// shows while playing); `None` where the script put something of another kind in it.
fn lua_to_value(v: &Value, kind: &FieldKind) -> Option<ScriptValue> {
    let number = |v: &Value| match v {
        Value::Number(n) => Some(*n),
        Value::Integer(n) => Some(*n as f64),
        _ => None,
    };
    match kind {
        FieldKind::Number | FieldKind::LayerMask => number(v).map(ScriptValue::Number),
        FieldKind::Bool => match v {
            Value::Boolean(b) => Some(ScriptValue::Bool(*b)),
            _ => None,
        },
        FieldKind::Text | FieldKind::Enum(_) => match v {
            Value::String(s) => Some(ScriptValue::Text(s.to_string_lossy())),
            _ => None,
        },
        FieldKind::Vector => vec3(v).map(ScriptValue::Vector),
        FieldKind::Color => vec3(v).map(|c| ScriptValue::Color(Color::rgb(c.x, c.y, c.z))),
        // An entity's handle: its `id`.
        FieldKind::Entity(_) => match v {
            Value::Nil => Some(ScriptValue::Entity(None)),
            Value::Table(t) => number(&t.get::<Value>("id").ok()?)
                .map(|id| ScriptValue::Entity(Some(EntityId(id as u64)))),
            _ => None,
        },
        FieldKind::Asset(_) => match v {
            Value::Nil => Some(ScriptValue::Asset(String::new())),
            Value::Table(t) => t.raw_get::<String>("guid").ok().map(ScriptValue::Asset),
            _ => None,
        },
        FieldKind::List(item) => match v {
            Value::Table(t) => t
                .sequence_values::<Value>()
                .map(|v| v.ok().and_then(|v| lua_to_value(&v, item)))
                .collect::<Option<Vec<_>>>()
                .map(ScriptValue::List),
            _ => None,
        },
        FieldKind::Curve => match v {
            Value::UserData(u) => u
                .borrow::<curves::LuaCurve>()
                .ok()
                .map(|c| ScriptValue::Curve(c.0.clone())),
            _ => None,
        },
        FieldKind::Gradient => match v {
            Value::UserData(u) => u
                .borrow::<curves::LuaGradient>()
                .ok()
                .map(|g| ScriptValue::Gradient(g.0.clone())),
            _ => None,
        },
        FieldKind::Graph(_) => None,
    }
}

fn plain_kind(v: &Value) -> Option<(FieldKind, ScriptValue)> {
    match v {
        Value::Number(n) => Some((FieldKind::Number, ScriptValue::Number(*n))),
        Value::Integer(n) => Some((FieldKind::Number, ScriptValue::Number(*n as f64))),
        Value::Boolean(b) => Some((FieldKind::Bool, ScriptValue::Bool(*b))),
        Value::String(s) => Some((FieldKind::Text, ScriptValue::Text(s.to_string_lossy()))),
        Value::Vector(_) => vec3(v).map(|v| (FieldKind::Vector, ScriptValue::Vector(v))),
        _ => None,
    }
}

/// A declared field (`Entity()`, `Range(…)`, `Field(…)`), or a plain value. `None` for
/// what isn't a field (functions, tables of the script's own) and for hidden fields.
fn field_from_lua(name: &str, v: &Value) -> Option<FieldInfo> {
    let Value::Table(t) = v else {
        let (kind, default) = plain_kind(v)?;
        return Some(FieldInfo {
            name: name.to_owned(),
            kind,
            default,
            range: None,
            integer: false,
            header: None,
            tooltip: None,
            decor: FieldDecor::default(),
            group: None,
        });
    };
    if !t.raw_get::<bool>("__field").unwrap_or(false) || t.get::<bool>("hide").unwrap_or(false) {
        return None;
    }
    let kind = declared_kind(t)?;
    let default_value: Value = t.get("default").unwrap_or(Value::Nil);
    let default = match &kind {
        FieldKind::Color => match vec3(&default_value) {
            Some(c) => ScriptValue::Color(Color::rgb(c.x, c.y, c.z)),
            None => kind.empty(),
        },
        FieldKind::Entity(_) | FieldKind::Asset(_) | FieldKind::List(_) => kind.empty(),
        FieldKind::Curve => match &default_value {
            Value::UserData(u) => u
                .borrow::<curves::LuaCurve>()
                .map_or_else(|_| kind.empty(), |c| ScriptValue::Curve(c.0.clone())),
            _ => kind.empty(),
        },
        FieldKind::Gradient => match &default_value {
            Value::UserData(u) => u
                .borrow::<curves::LuaGradient>()
                .map_or_else(|_| kind.empty(), |g| ScriptValue::Gradient(g.0.clone())),
            _ => kind.empty(),
        },
        FieldKind::LayerMask => plain_kind(&default_value).map_or_else(|| kind.empty(), |(_, d)| d),
        _ => plain_kind(&default_value).map_or_else(|| kind.empty(), |(_, d)| d),
    };
    let min = t.get::<Option<f64>>("min").ok().flatten();
    let max = t.get::<Option<f64>>("max").ok().flatten();
    let integer = kind == FieldKind::Number
        && t.get::<Option<bool>>("integer")
            .ok()
            .flatten()
            .unwrap_or(false);
    let default = match default {
        ScriptValue::Number(n) if integer => ScriptValue::Number(n.round()),
        other => other,
    };
    Some(FieldInfo {
        name: name.to_owned(),
        kind,
        default,
        range: min.zip(max),
        integer,
        header: t.get::<Option<String>>("header").ok().flatten(),
        tooltip: t.get::<Option<String>>("tooltip").ok().flatten(),
        decor: FieldDecor {
            space: t
                .get::<Option<f32>>("space")
                .ok()
                .flatten()
                .unwrap_or(0.0)
                .clamp(0.0, 200.0),
            separator: t
                .get::<Option<bool>>("separator")
                .ok()
                .flatten()
                .unwrap_or(false),
            image: t.get::<Option<String>>("image").ok().flatten(),
            image_height: t
                .get::<Option<f32>>("image_height")
                .ok()
                .flatten()
                .unwrap_or(64.0)
                .clamp(8.0, 512.0),
            note: t.get::<Option<String>>("note").ok().flatten(),
        },
        group: t
            .get::<Option<String>>("group")
            .ok()
            .flatten()
            .filter(|g| !g.trim().is_empty()),
    })
}

fn declared_kind(t: &Table) -> Option<FieldKind> {
    let kind: String = t.get("kind").ok()?;
    Some(match kind.as_str() {
        "number" => FieldKind::Number,
        "bool" => FieldKind::Bool,
        "text" => FieldKind::Text,
        "vector" => FieldKind::Vector,
        "color" => FieldKind::Color,
        "entity" => FieldKind::Entity(t.get::<Vec<String>>("requires").unwrap_or_default()),
        "asset" => FieldKind::Asset(t.get("asset").unwrap_or_default()),
        "enum" => FieldKind::Enum(t.get::<Vec<String>>("options").unwrap_or_default()),
        "curve" => FieldKind::Curve,
        "gradient" => FieldKind::Gradient,
        "layer_mask" => FieldKind::LayerMask,
        "graph" => FieldKind::Graph(
            t.get::<Option<f32>>("height")
                .ok()
                .flatten()
                .unwrap_or(GRAPH_HEIGHT)
                .clamp(60.0, 480.0),
        ),
        "list" => {
            let item: Value = t.get("item").unwrap_or(Value::Nil);
            let kind = match &item {
                Value::Table(it) => declared_kind(it)?,
                other => plain_kind(other)?.0,
            };
            FieldKind::List(Box::new(kind))
        }
        _ => return None,
    })
}

const UPSCALERS: [(Upscaler, &str); 3] = [
    (Upscaler::Bilinear, "Bilinear"),
    (Upscaler::DittoSr, "DittoSR"),
    (Upscaler::Point, "Point"),
];
const SHADOWS: [(ShadowQuality, &str); 4] = [
    (ShadowQuality::Off, "Off"),
    (ShadowQuality::Low, "Low"),
    (ShadowQuality::Medium, "Medium"),
    (ShadowQuality::High, "High"),
];
const TEXTURE_QUALITY: [(TextureQuality, &str); 4] = [
    (TextureQuality::VeryLow, "VeryLow"),
    (TextureQuality::Low, "Low"),
    (TextureQuality::Medium, "Medium"),
    (TextureQuality::High, "High"),
];
const FRAME_GENERATION: [(FrameGeneration, &str); 5] = [
    (FrameGeneration::Off, "Off"),
    (FrameGeneration::X2, "2x"),
    (FrameGeneration::X3, "3x"),
    (FrameGeneration::X4, "4x"),
    (FrameGeneration::Auto, "Auto"),
];
const HDR_OUTPUT: [(HdrOutput, &str); 3] = [
    (HdrOutput::Off, "Off"),
    (HdrOutput::On, "On"),
    (HdrOutput::Auto, "Auto"),
];
const SHADOW_FILTERING: [(ShadowFiltering, &str); 4] = [
    (ShadowFiltering::PerLight, "PerLight"),
    (ShadowFiltering::Hard, "Hard"),
    (ShadowFiltering::Soft, "Soft"),
    (ShadowFiltering::Pcss, "PCSS"),
];

fn name_of<T: PartialEq + Copy>(list: &[(T, &'static str)], v: T) -> &'static str {
    list.iter().find(|(x, _)| *x == v).map_or("", |(_, n)| n)
}

fn value_of<T: PartialEq + Copy>(list: &[(T, &'static str)], name: &str, default: T) -> T {
    list.iter()
        .find(|(_, n)| *n == name)
        .map_or(default, |(x, _)| *x)
}

/// Graphics settings as `Graphics` holds them.
fn graphics_table(lua: &Lua, g: &GraphicsSettings) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("render_scale", g.scale())?;
    t.set("upscaler", name_of(&UPSCALERS, g.upscaler))?;
    t.set("sharpness", g.dittosr_sharpness)?;
    t.set("shadows", name_of(&SHADOWS, g.shadows))?;
    t.set("shadow_distance", g.shadow_distance)?;
    t.set("shadow_cascades", g.cascades())?;
    t.set("cascade_split", g.split())?;
    t.set(
        "shadow_filtering",
        name_of(&SHADOW_FILTERING, g.shadow_filtering),
    )?;
    t.set("shadow_softness", g.softness())?;
    t.set(
        "texture_quality",
        name_of(&TEXTURE_QUALITY, g.texture_quality),
    )?;
    t.set("reflection_probes", g.reflection_probes)?;
    t.set("occlusion_culling", g.occlusion_culling)?;
    t.set(
        "order_independent_transparency",
        g.order_independent_transparency,
    )?;
    t.set("vsync", g.vsync)?;
    t.set(
        "frame_generation",
        name_of(&FRAME_GENERATION, g.frame_generation),
    )?;
    t.set("hdr_output", name_of(&HDR_OUTPUT, g.hdr_output))?;
    t.set("paper_white", g.paper_white)?;
    t.set("peak_brightness", g.peak_brightness)?;
    t.set("ray_tracing", g.ray_tracing)?;
    t.set("ray_traced_shadows", g.ray_traced_shadows)?;
    Ok(t)
}

/// Graphics settings from `Graphics`, over `d` (what scripts can't set, as the host gave it).
fn graphics_from_table(t: &Table, d: &GraphicsSettings) -> GraphicsSettings {
    let num = |k: &str, d: f32| t.get::<f32>(k).unwrap_or(d);
    let flag = |k: &str, d: bool| t.get::<bool>(k).unwrap_or(d);
    let text = |k: &str| t.get::<String>(k).unwrap_or_default();
    GraphicsSettings {
        render_scale: num("render_scale", d.render_scale),
        upscaler: value_of(&UPSCALERS, &text("upscaler"), d.upscaler),
        dittosr_sharpness: num("sharpness", d.dittosr_sharpness),
        shadows: value_of(&SHADOWS, &text("shadows"), d.shadows),
        shadow_distance: num("shadow_distance", d.shadow_distance),
        shadow_cascades: t.get::<u32>("shadow_cascades").unwrap_or(d.shadow_cascades),
        cascade_split: num("cascade_split", d.cascade_split),
        shadow_filtering: value_of(
            &SHADOW_FILTERING,
            &text("shadow_filtering"),
            d.shadow_filtering,
        ),
        shadow_softness: num("shadow_softness", d.shadow_softness),
        texture_quality: value_of(
            &TEXTURE_QUALITY,
            &text("texture_quality"),
            d.texture_quality,
        ),
        reflection_probes: flag("reflection_probes", d.reflection_probes),
        occlusion_culling: flag("occlusion_culling", d.occlusion_culling),
        order_independent_transparency: flag(
            "order_independent_transparency",
            d.order_independent_transparency,
        ),
        vsync: flag("vsync", d.vsync),
        frame_generation: value_of(
            &FRAME_GENERATION,
            &text("frame_generation"),
            d.frame_generation,
        ),
        hdr_output: value_of(&HDR_OUTPUT, &text("hdr_output"), d.hdr_output),
        paper_white: num("paper_white", d.paper_white),
        peak_brightness: num("peak_brightness", d.peak_brightness),
        post_profile: d.post_profile.clone(),
        subsurface_scattering: d.subsurface_scattering,
        light_layers: d.light_layers,
        light_layer_names: d.light_layer_names.clone(),
        ray_tracing: flag("ray_tracing", d.ray_tracing),
        ray_traced_shadows: flag("ray_traced_shadows", d.ray_traced_shadows),
    }
}

/// Each post-processing effect's settings for volumes' (`post_volume.bloom`): `{ bloom = { enabled =
/// "boolean", intensity = "number", tint = "vector", … }, … }`, a choice as its names.
fn post_settings_table(lua: &Lua) -> mlua::Result<Table> {
    use umbara_scene::volume::SettingKind;
    let all = lua.create_table()?;
    for (effect, settings) in umbara_scene::volume::post_settings() {
        let t = lua.create_table()?;
        for (name, kind) in settings {
            match kind {
                SettingKind::Number => t.set(name, "number")?,
                SettingKind::Boolean => t.set(name, "boolean")?,
                SettingKind::Vector => t.set(name, "vector")?,
                SettingKind::Choice(names) => t.set(name, names)?,
            }
        }
        all.set(effect, t)?;
    }
    Ok(all)
}

/// The project's post-processing profiles, as volumes' effects read them.
#[derive(Default)]
pub(crate) struct PostProfiles {
    pub by_guid: HashMap<String, umbara_scene::components::PostProfile>,
    /// The graphics settings' default profile: a volume's without its own.
    pub default_guid: String,
}

impl PostProfiles {
    /// The profile `guid` names (empty: the default one); a profile with every effect off
    /// when there's none.
    pub fn get(&self, guid: &str) -> umbara_scene::components::PostProfile {
        let guid = if guid.is_empty() {
            self.default_guid.as_str()
        } else {
            guid
        };
        self.by_guid.get(guid).cloned().unwrap_or_default()
    }
}

/// A new sandboxed Luau state with the engine API in its globals.
type ModuleSet = Rc<RefCell<modules::Modules>>;

fn new_state() -> mlua::Result<(Lua, Table, Table, ModuleSet)> {
    let lua = Lua::new();
    let engine = lua.create_table()?;
    engine.set("post_settings", post_settings_table(&lua)?)?;
    let api: Table = lua
        .load(PRELUDE)
        .set_name("@umbara/prelude.luau")
        .call(engine.clone())?;
    let globals = lua.globals();
    for name in [
        "Time",
        "Input",
        "Log",
        "Scene",
        "print",
        "wait",
        "wait_frames",
        "wait_realtime",
        "Entity",
        "Prefab",
        "Texture",
        "Color",
        "Range",
        "GameScript",
        "Layers",
        "Graphics",
        "Lighting",
        "Physics",
        "Navigation",
        "Terrain",
        "Screen",
        "Camera",
        "Audio",
        "Save",
        "Data",
        "AudioClip",
        "DataFile",
        "AnimationClip",
        "Enum",
        "List",
        "Field",
        "Curve",
        "Gradient",
        "LayerMask",
        "Graph",
        "Material",
        "Mesh",
        "Model",
        "Shape",
        "Font",
        "AnimatorController",
        "App",
        "Debug",
        "Shader",
        "UI",
        "Http",
        "Net",
        "Page",
    ] {
        globals.set(name, api.get::<Value>(name)?)?;
    }
    globals.set("Quat", quat::library(&lua)?)?;
    let maths = maths::library(&lua, engine.clone())?;
    curves::register(&lua, &engine, &maths)?;
    globals.set("Maths", maths)?;
    globals.set("Random", maths::random_library(&lua, maths::clock_seed())?)?;
    globals.set("Plane", maths::plane_library(&lua)?)?;
    globals.set("Bounds", maths::bounds_library(&lua)?)?;
    let modules = ModuleSet::default();
    modules::register(&lua, modules.clone())?;
    // Maths the same on every platform, before the sandbox freezes the libraries (and before
    // any script reads them).
    lua.set_compiler(compiler());
    portable_math(&lua)?;
    lua.sandbox(true)?;
    Ok((lua, engine, api, modules))
}

/// Values as [`Runtime::eval`] says them: comma-separated, `nil` for none.
fn describe_values(lua: &Lua, values: &mlua::MultiValue) -> String {
    if values.is_empty() {
        return "nil".to_owned();
    }
    values
        .iter()
        .map(|v| describe_value(lua, v, 0))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A value as text: as `tostring` says it, a string quoted, a table's fields (two levels
/// deep, the first 32 of each) in braces.
fn describe_value(lua: &Lua, v: &Value, depth: usize) -> String {
    const MOST: usize = 32;
    let tostring = || {
        lua.globals()
            .get::<Function>("tostring")
            .and_then(|f| f.call::<String>(v.clone()))
            .unwrap_or_else(|_| v.type_name().to_owned())
    };
    match v {
        Value::String(s) => format!("{:?}", s.to_string_lossy()),
        Value::Table(t) => {
            // One that says itself (a class's instance with __tostring) does.
            if t.metatable()
                .is_some_and(|m| m.contains_key("__tostring").unwrap_or(false))
            {
                return tostring();
            }
            if depth >= 2 {
                return "{…}".to_owned();
            }
            let mut parts = Vec::new();
            let mut more = false;
            let len = t.raw_len();
            for (i, item) in t.clone().pairs::<Value, Value>().flatten().enumerate() {
                if i >= MOST {
                    more = true;
                    break;
                }
                let (k, val) = item;
                let val = describe_value(lua, &val, depth + 1);
                match k {
                    Value::Integer(n) if n >= 1 && (n as usize) <= len => parts.push(val),
                    Value::String(s) => parts.push(format!("{} = {val}", s.to_string_lossy())),
                    other => parts.push(format!("[{}] = {val}", describe_value(lua, &other, 2))),
                }
            }
            if more {
                parts.push("…".to_owned());
            }
            if parts.is_empty() {
                "{}".to_owned()
            } else {
                format!("{{{}}}", parts.join(", "))
            }
        }
        _ => tostring(),
    }
}

/// Loads a script (source or bytecode): evaluates it and checks it returns a table.
/// A script's code compiled, not run yet: what running it returns is its class.
fn compile_class(lua: &Lua, api: &Table, code: &[u8], chunk_name: &str) -> mlua::Result<Function> {
    // Compiled with the live tables answering nil, so their fields are read when they run.
    let set_loading = api.get::<Function>("set_loading").ok();
    let loading = |on: bool| {
        if let Some(f) = &set_loading {
            let _ = f.call::<()>(on);
        }
    };
    loading(true);
    let function = lua
        .load(code)
        .set_name(format!("@{chunk_name}"))
        .into_function();
    loading(false);
    if let Ok(f) = &function {
        debugger::compiled(lua, f, chunk_name);
    }
    function
}

fn load_class(lua: &Lua, api: &Table, code: &[u8], chunk_name: &str) -> Result<Table, String> {
    let function = compile_class(lua, api, code, chunk_name);
    match function.and_then(|f| f.call::<Value>(())) {
        Ok(Value::Table(t)) => Ok(t),
        Ok(_) => Err(format!("{chunk_name}: the script must return a table")),
        Err(e) => Err(e.to_string()),
    }
}

/// The functions the engine calls on a script by name, as its life goes.
const LIFECYCLE: [&str; 8] = [
    "init",
    "start",
    "update",
    "physics_update",
    "post_update",
    "on_enable",
    "on_disable",
    "on_destroy",
];

/// What `class` (the script `name`) sets where a function of its life is called for: a field
/// called `start` (`Follower.start = 0`) instead of the function, which then never runs.
fn lifecycle_taken(class: &Table, name: &str) -> Vec<String> {
    LIFECYCLE
        .iter()
        .filter_map(|&f| match class.raw_get::<Value>(f) {
            Ok(Value::Function(_) | Value::Nil) | Err(_) => None,
            Ok(v) => {
                let kind = match v {
                    Value::Integer(_) | Value::Number(_) => "number",
                    other => other.type_name(),
                };
                Some(format!(
                    "{}: {f} is a {kind} where a function goes: {f}() won't run (give the field                      another name)",
                    class_name(name),
                ))
            }
        })
        .collect()
}

/// The fields a script shows in the inspector, in the order the file sets them: its table's
/// numbers, booleans, strings and vectors, and what it declares (`Entity()`, `Prefab()`,
/// `Color()`, `Range()`, `Enum()`, `List()`, `Field(value, { header, tooltip, group… })`). Not
/// functions, nor names starting with `_`.
/// The functions a script's class has that an interface event can call (in the file's order;
/// not its lifecycle's own: `init`, `start`, `update`…, nor those starting with `_`).
/// How long the editor lets a script's top-level code run to read its functions or fields:
/// a file with an endless loop at its top hung the editor when it was selected.
const READ_BUDGET: Duration = Duration::from_millis(500);

/// Lua that stops a script running past [`READ_BUDGET`] (each interrupt after it raises, so
/// a pcall doesn't keep it going).
fn time_limited(lua: &Lua) {
    let deadline = Instant::now() + READ_BUDGET;
    lua.set_interrupt(move |_| {
        if Instant::now() > deadline {
            Err(mlua::Error::runtime(
                "the script ran too long to be read (an endless loop at its top?)",
            ))
        } else {
            Ok(VmState::Continue)
        }
    });
}

pub fn script_functions(path: &Path) -> Result<Vec<String>, String> {
    let (lua, _, api, modules) = new_state().map_err(|e| e.to_string())?;
    time_limited(&lua);
    modules.borrow_mut().disk = path.parent().map(Path::to_owned);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if std::fs::read(path).is_ok_and(|b| wasm::is_module(&b)) {
        return Ok(Vec::new());
    }
    let source = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let table = load_class(&lua, &api, source.as_bytes(), &name)?;
    let mut out: Vec<(usize, String)> = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let Ok((Value::String(k), Value::Function(_))) = pair else {
            continue;
        };
        let k = k.to_string_lossy();
        if k.starts_with('_') || LIFECYCLE.contains(&k.as_str()) {
            continue;
        }
        let at = [format!(":{k}("), format!(".{k}("), format!(".{k} =")]
            .iter()
            .filter_map(|p| source.find(p.as_str()))
            .min()
            .unwrap_or(usize::MAX);
        out.push((at, k));
    }
    out.sort();
    Ok(out.into_iter().map(|(_, k)| k).collect())
}

pub fn script_fields(path: &Path) -> Result<Vec<FieldInfo>, String> {
    let (lua, _, api, modules) = new_state().map_err(|e| e.to_string())?;
    time_limited(&lua);
    // Modules it requires, from the files beside it.
    modules.borrow_mut().disk = path.parent().map(Path::to_owned);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if std::fs::read(path).is_ok_and(|b| wasm::is_module(&b)) {
        return Ok(Vec::new());
    }
    let source = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let table = load_class(&lua, &api, source.as_bytes(), &name)?;
    let mut fields: Vec<(usize, FieldInfo)> = Vec::new();
    for pair in table.pairs::<Value, Value>() {
        let Ok((Value::String(k), v)) = pair else {
            continue;
        };
        let k = k.to_string_lossy();
        if k.starts_with('_') {
            continue;
        }
        if let Some(info) = field_from_lua(&k, &v) {
            let at = source.find(&format!(".{k}")).unwrap_or(usize::MAX);
            fields.push((at, info));
        }
    }
    fields.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    Ok(fields.into_iter().map(|(_, f)| f).collect())
}

impl Runtime {
    /// A runtime for `scene`'s scripts, found through `source`. Problems loading scripts are
    /// logged, not fatal: the other scripts still run.
    pub fn new(scene: &Scene, source: &dyn ScriptSource) -> Result<Runtime, String> {
        Self::build(scene, source, None)
    }

    /// As `new`, its scripts run with a debugger: they stop at its breakpoints, and run
    /// interpreted (a little slower: native code can't stop).
    pub fn new_debugged(
        scene: &Scene,
        source: &dyn ScriptSource,
        debugger: &Debugger,
    ) -> Result<Runtime, String> {
        Self::build(scene, source, Some(debugger))
    }

    fn build(
        scene: &Scene,
        source: &dyn ScriptSource,
        debugger: Option<&Debugger>,
    ) -> Result<Runtime, String> {
        let (lua, engine, api, modules) = new_state().map_err(|e| e.to_string())?;
        modules.borrow_mut().codes = source
            .modules()
            .into_iter()
            .map(|c| (c.name.clone(), c))
            .collect();
        let deadline = Rc::new(RefCell::new(Instant::now() + BUDGET));
        let d = deadline.clone();
        // Asked often (at calls and loops), so the clock is read one time in 256.
        let ticks = std::cell::Cell::new(0u8);
        // The deadline it ran past: until it's given another, every interrupt raises again.
        // A pcall catches the error like any other; raised only one time in 256, a loop
        // round a pcall'd endless loop caught it every time and never ended.
        let ran_past = std::cell::Cell::new(None::<Instant>);
        lua.set_interrupt(move |_| {
            let deadline = *d.borrow();
            let past = ran_past.get() == Some(deadline) || {
                ticks.set(ticks.get().wrapping_add(1));
                ticks.get() == 0 && Instant::now() > deadline
            };
            if past {
                ran_past.set(Some(deadline));
                Err(mlua::Error::runtime(
                    "the script ran too long (an endless loop?)",
                ))
            } else {
                Ok(VmState::Continue)
            }
        });
        // Each callback the prelude runs in a loop (Input.on's, the page's, the network's)
        // has the whole budget too.
        let d = deadline.clone();
        let rearm = lua
            .create_function(move |_, ()| {
                *d.borrow_mut() = Instant::now() + BUDGET;
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        engine.set("rearm", rearm).map_err(|e| e.to_string())?;
        let logs = Rc::new(RefCell::new(Vec::new()));
        let mut rt = Runtime {
            wasm: wasm::Modules::new(logs.clone()),
            lua,
            engine,
            frame_slot: bindings::FrameSlot::default(),
            api,
            classes: HashMap::new(),
            instances: Vec::new(),
            prefabs: HashMap::new(),
            scenes: scenes::Shared::default(),
            leaving: None,
            destroy: RefCell::new(Vec::new()),
            clock: RefCell::new(Clock::default()),
            fixed_left: 0.0,
            lockstep_left: 0.0,
            lockstep_input: None,
            unscaled_time: 0.0,
            actions: RefCell::new(ActionsState::default()),
            logs,
            deadline,
            time: 0.0,
            frame: 0,
            physics: RefCell::new(umbara_physics::Physics::default()),
            graphics_base: GraphicsSettings::default(),
            audio: RefCell::new(AudioState::default()),
            rumbles: RefCell::new(Vec::new()),
            warned: RefCell::default(),
            post: PostProfiles::default(),
            ui_events: Vec::new(),
            anims: RefCell::new(animation::Animations::default()),
            nav: RefCell::new(navigation::Navigation::default()),
            saves: Rc::new(RefCell::new(save::Saves::in_memory())),
            net: Rc::new(RefCell::new(net::NetState::new(net::default_host()))),
            page: Rc::new(RefCell::new(page::PageState::new(Box::new(
                page::NoPage::default(),
            )))),
            made: procedural::Shared::default(),
            app: app::Shared::default(),
            app_events: Vec::new(),
            quitting: false,
            debug: debug::Shared::default(),
            ui_view: ui::Shared::default(),
            modules: modules.clone(),
            debugging: debugger.is_some(),
        };
        if let Some(d) = debugger {
            // Every line where it was written, and the locals' names: nothing inlined away.
            rt.lua
                .set_compiler(compiler().set_optimization_level(0).set_debug_level(2));
            debugger::attach(&rt.lua, d.shared.clone(), rt.deadline.clone(), BUDGET);
        }
        rt.made.borrow_mut().assets = source.assets_folder();
        bindings::register(&rt.lua, &rt.engine, &rt.frame_slot).map_err(|e| e.to_string())?;
        save::register(&rt.lua, &rt.engine, &rt.saves, &rt.logs).map_err(|e| e.to_string())?;
        net::register(&rt.lua, &rt.engine, rt.net.clone()).map_err(|e| e.to_string())?;
        page::register(&rt.lua, &rt.engine, rt.page.clone()).map_err(|e| e.to_string())?;
        procedural::register(&rt.lua, &rt.engine, rt.made.clone()).map_err(|e| e.to_string())?;
        app::register(&rt.lua, &rt.engine, rt.app.clone()).map_err(|e| e.to_string())?;
        debug::register(&rt.lua, &rt.engine, rt.debug.clone()).map_err(|e| e.to_string())?;
        scenes::register(&rt.lua, &rt.engine, rt.scenes.clone()).map_err(|e| e.to_string())?;
        ui::register(&rt.lua, &rt.engine, rt.ui_view.clone()).map_err(|e| e.to_string())?;
        let files = Rc::new(data::DataFiles::new(source.data_files()));
        rt.post.by_guid = source.post_profiles().into_iter().collect();
        data::register(&rt.lua, &rt.engine, &files).map_err(|e| e.to_string())?;
        rt.set_layers(&umbara_scene::tags::TagsAndLayers::default().layers);
        rt.load_scripts(scene, &scene.walk(), source);
        rt.know_scripts(source);
        // The meshes its colliders are made from, asked for now: the host provides them
        // before the first frame, and they're there for its first step.
        rt.physics.borrow_mut().ask_meshes(scene);
        Ok(rt)
    }

    /// The classes and prefabs `entities`' scripts need (those their fields point at, and
    /// those their own scripts point at), then their instances.
    fn load_scripts(&mut self, scene: &Scene, entities: &[Entity], source: &dyn ScriptSource) {
        let mut prefabs: HashMap<String, Prefab> = std::mem::take(&mut self.prefabs);
        let mut scripts: Vec<String> = Vec::new();
        let mut todo: Vec<String> = Vec::new();
        let look = |data: &[Scripts], scripts: &mut Vec<String>, todo: &mut Vec<String>| {
            for s in data {
                for slot in &s.slots {
                    if !slot.script.is_none() {
                        scripts.push(slot.script.guid().to_owned());
                    }
                    for f in &slot.fields {
                        f.value.assets(&mut |g| todo.push(g.to_owned()));
                    }
                }
            }
        };
        let in_scene: Vec<Scripts> = entities
            .iter()
            .filter_map(|&e| scene.get::<Scripts>(e))
            .collect();
        look(&in_scene, &mut scripts, &mut todo);
        while let Some(guid) = todo.pop() {
            if prefabs.contains_key(&guid) {
                continue;
            }
            let Some(data) = source.prefab(&guid) else {
                continue;
            };
            let p = Prefab::new(guid.clone(), data);
            let inner: Vec<Scripts> = p
                .template()
                .walk()
                .into_iter()
                .filter_map(|e| p.template().get::<Scripts>(e))
                .collect();
            look(&inner, &mut scripts, &mut todo);
            prefabs.insert(guid, p);
        }
        self.prefabs = prefabs;
        scripts.sort();
        scripts.dedup();
        for guid in &scripts {
            if self.classes.contains_key(guid) || self.wasm.knows(guid) {
                continue;
            }
            // A WebAssembly module: run by the modules, not Luau.
            if let Ok(code) = source.script(guid)
                && wasm::is_module(&code.code)
            {
                if let Err(err) = self.wasm.load(guid, &code.name, &code.code, code.file) {
                    self.log(Level::Error, err);
                }
                continue;
            }
            if let Err(err) = self.class(guid, source) {
                self.log(Level::Error, err);
            }
        }
        self.add_instances(scene, entities.iter().copied());
    }

    /// Another scene takes over: the scripts of what doesn't live on (`Scene.dont_destroy`)
    /// hear `on_disable` and `on_destroy` and go, what lives on moves into `next` (scripts and
    /// all), and `next`'s scripts start. The runtime goes on: time, saves, settings, the
    /// scripts' own state on what lived on. With nothing living on, the scripts start over as
    /// on a first load: their code runs again, and so do the modules they require (what those
    /// kept in their own variables is gone); with something, they're kept, as what lived on
    /// still holds them.
    pub fn change_scene(&mut self, scene: &mut Scene, mut next: Scene, source: &dyn ScriptSource) {
        let keep: Vec<Entity> = scene
            .roots()
            .iter()
            .copied()
            .filter(|&r| scene.has::<umbara_scene::Persistent>(r))
            .collect();
        let kept: std::collections::HashSet<EntityId> = keep
            .iter()
            .flat_map(|&r| scene.subtree(r))
            .map(|e| scene.id(e))
            .collect();
        let leaving: std::collections::HashSet<EntityId> = self
            .instances
            .iter()
            .map(|i| i.entity)
            .filter(|id| !kept.contains(id))
            .collect();
        self.leaving = Some(leaving.clone());
        self.update_frame(scene, 0.0, &Input::default(), None);
        self.leaving = None;
        self.instances.retain(|i| kept.contains(&i.entity));
        let fresh_start = keep.is_empty();
        if fresh_start {
            self.classes.clear();
            self.prefabs.clear();
            if let Ok(f) = self.api.get::<Function>("forget_classes") {
                let _ = f.call::<()>(());
            }
            if let Err(e) = modules::forget(&self.lua) {
                self.log(Level::Error, format!("Scene.load: {e}"));
            }
        }
        let gone: Vec<EntityId> = scene
            .walk()
            .into_iter()
            .map(|e| scene.id(e))
            .filter(|id| !kept.contains(id))
            .collect();
        self.wasm.destroyed(scene, &gone);
        self.wasm.retain(|id| kept.contains(&id));
        // Everything that goes, scripted or not (an element UI.button made keeps its
        // `on_click` by its id).
        if let Ok(forget) = self.api.get::<Function>("forget") {
            for id in leaving
                .iter()
                .chain(gone.iter().filter(|id| !leaving.contains(id)))
            {
                let _ = forget.call::<()>(id.0 as f64);
            }
        }
        // The same scene again has the same ids: one of the next scene's that's also one of
        // what lives on gets a new id as it moves in, so both are there.
        scene.move_into(&keep, &mut next);
        next.shader_globals = std::mem::take(&mut scene.shader_globals);
        *scene = next;
        // A new world for the new scene, as the game has its physics now.
        let settings = self.physics.borrow().settings().clone();
        *self.physics.borrow_mut() = umbara_physics::Physics::new(settings);
        *self.nav.borrow_mut() = navigation::Navigation::default();
        self.physics.borrow_mut().ask_meshes(scene);
        // Only what lived on keeps its playheads and its pending destroys: the next scene's
        // entities may have the ids of the last one's (the same scene loaded again).
        self.anims.borrow_mut().retain(|id| kept.contains(&id));
        self.destroy
            .borrow_mut()
            .retain(|(id, _)| kept.contains(id));
        self.ui_events.clear();
        let fresh: Vec<Entity> = scene
            .walk()
            .into_iter()
            .filter(|&e| !kept.contains(&scene.id(e)))
            .collect();
        self.load_scripts(scene, &fresh, source);
        if fresh_start {
            self.know_scripts(source);
        }
    }

    /// Another scene loaded on top of this one (`Scene.load_additive`): copies of its
    /// entities (with ids of their own) join the scene, marked as `name`'s for
    /// `Scene.unload`, and their scripts start.
    pub fn add_scene(
        &mut self,
        scene: &mut Scene,
        other: &Scene,
        name: &str,
        source: &dyn ScriptSource,
    ) {
        let (tops, made) = scene.paste_mapped(&other.to_data(), None, None);
        for &t in &tops {
            scene.insert(t, umbara_scene::LoadedScene(name.to_owned()));
        }
        let mut entities: Vec<Entity> = made.into_values().collect();
        scene.sort_in_hierarchy_order(&mut entities);
        let mut physics = self.physics.borrow_mut();
        physics.mark_stale();
        physics.ask_meshes(scene);
        drop(physics);
        self.load_scripts(scene, &entities, source);
    }

    /// The scenes scripts asked for since the last call, in order: load them (each replacing
    /// the scene with [`Runtime::change_scene`], or added with [`Runtime::add_scene`]).
    pub fn take_scene_requests(&mut self) -> Vec<SceneRequest> {
        std::mem::take(&mut self.scenes.borrow_mut().requests)
    }

    /// How far an asynchronous load is (0 to 1).
    pub fn set_load_progress(&mut self, op: u64, progress: f32) {
        if let Some(o) = self.scenes.borrow_mut().ops.get_mut(&op) {
            o.progress = progress.clamp(0.0, 1.0);
        }
    }

    /// Whether scripts let a loaded scene take over (`allow_activation`).
    pub fn activation_allowed(&self, op: u64) -> bool {
        self.scenes
            .borrow()
            .ops
            .get(&op)
            .is_none_or(|o| o.allow_activation)
    }

    /// An asynchronous load ended: its scene took over (or `error` says why it couldn't).
    pub fn finish_load(&mut self, op: u64, error: Option<String>) {
        let mut scenes = self.scenes.borrow_mut();
        if let Some(o) = scenes.ops.get_mut(&op) {
            o.done = true;
            if error.is_none() {
                o.progress = 1.0;
            }
            o.error = error;
        }
        scenes.prune();
    }

    /// Instances for the scripts on `entities`, from the classes loaded already.
    fn add_instances(&mut self, scene: &Scene, entities: impl IntoIterator<Item = Entity>) {
        // Those there already, found once (not by going through them for every slot).
        let mut made: std::collections::HashSet<(EntityId, usize)> =
            self.instances.iter().map(|i| (i.entity, i.slot)).collect();
        for e in entities {
            self.add_entity_instances(scene, e, &mut made);
        }
    }

    /// Instances for the scripts on `e`, but those in `made` (which they join).
    fn add_entity_instances(
        &mut self,
        scene: &Scene,
        e: Entity,
        made: &mut std::collections::HashSet<(EntityId, usize)>,
    ) {
        let Some(scripts) = scene.get::<Scripts>(e) else {
            return;
        };
        let id = scene.id(e);
        for (index, slot) in scripts.slots.iter().enumerate() {
            // Made already (by Scene.instantiate, the same frame).
            if slot.script.is_none() || made.contains(&(id, index)) {
                continue;
            }
            let guid = slot.script.guid().to_owned();
            if self.wasm.knows(&guid) {
                if let Err(err) = self.wasm.instantiate(id, index, &guid) {
                    self.log(Level::Error, err);
                }
                continue;
            }
            let Some(Ok(class)) = self.classes.get(&guid) else {
                continue;
            };
            let name = class_name(&class.name);
            let class = class.table.clone();
            let class_table = class.clone();
            let made_now = (|| -> mlua::Result<Table> {
                let fields = self.lua.create_table()?;
                for f in &slot.fields {
                    fields.set(
                        f.name.as_str(),
                        value_to_lua(&self.lua, &self.api, &f.value)?,
                    )?;
                }
                let make: Function = self.api.get("instance")?;
                make.call((class, scene.id(e).0 as f64, fields, index, name))
            })();
            match made_now {
                Ok(table) => {
                    made.insert((id, index));
                    self.instances.push(Instance {
                        entity: scene.id(e),
                        slot: index,
                        guid,
                        table,
                        class: Some(class_table),
                        awoken: false,
                        enabled: false,
                        started: false,
                        failed: false,
                    });
                }
                Err(err) => self.log(Level::Error, err.to_string()),
            }
        }
    }

    /// The project's physics settings: gravity, the fixed step (also `Time.fixed_dt`), the
    /// layer collision matrix.
    pub fn set_physics_settings(&mut self, s: &umbara_scene::settings::PhysicsSettings) {
        self.clock.borrow_mut().fixed_dt = f64::from(s.timestep());
        self.physics.borrow_mut().set_settings(s.clone());
        // Deterministic: random numbers the same every time too.
        if s.determinism.lockstep() {
            let seed = self
                .lua
                .globals()
                .get::<Table>("math")
                .and_then(|m| m.get::<Function>("randomseed"))
                .and_then(|f| f.call::<()>(0));
            if let Err(e) = seed {
                self.log(Level::Warning, format!("math.randomseed: {e}"));
            }
        }
    }

    /// Whether the game runs deterministically (Project Settings > Physics > Determinism).
    fn lockstep(&self) -> bool {
        self.physics.borrow().settings().determinism.lockstep()
    }

    /// The animation clips Animation components play that weren't provided yet: the host
    /// provides them with [`Runtime::provide_animation_clip`].
    pub fn wanted_animation_clips(&mut self) -> Vec<String> {
        self.anims.borrow_mut().wanted.drain().collect()
    }

    /// The animator controllers Animator components use that weren't provided yet.
    pub fn wanted_animators(&mut self) -> Vec<String> {
        self.anims.borrow_mut().wanted_controllers.drain().collect()
    }

    /// What entity `id`'s Animator is doing, for the editor's Animator tab: its
    /// controller, and each layer's state, the state it fades from and how far through its
    /// state it is. `None` before it ran.
    pub fn animator_live(&self, id: EntityId) -> Option<LiveAnimator> {
        let anims = self.anims.borrow();
        let (guid, run) = anims.runs.get(&id)?;
        let c = anims.controllers.get(guid)?;
        let clips = &anims.clips;
        let layers = (0..run.layers.len())
            .filter_map(|i| {
                let info = run.state_info(c, i, &|g| clips.get(g))?;
                let progress = if info.looping {
                    info.normalized_time.fract()
                } else {
                    info.normalized_time.min(1.0)
                };
                Some(LiveLayer {
                    state: info.name,
                    from: info.previous,
                    progress,
                })
            })
            .collect();
        Some(LiveAnimator {
            controller: guid.clone(),
            layers,
        })
    }

    /// How an entity's Animator runs, in a line: each layer's state (the one it fades from,
    /// and a layer's weight when not the base), then the parameters. `None` before it ran.
    pub fn animator_state(&self, id: EntityId) -> Option<String> {
        use umbara_scene::animator::ParameterKind;
        let anims = self.anims.borrow();
        let (guid, run) = anims.runs.get(&id)?;
        let c = anims.controllers.get(guid)?;
        let mut parts = Vec::new();
        for (i, layer) in run.layers.iter().enumerate() {
            let Some(m) = c.machine(i) else { continue };
            let name = |s: usize| m.states.get(s).map_or("?", |s| s.name.as_str());
            let mut text = if i == 0 {
                String::new()
            } else {
                let label = c.layers.get(i - 1).map_or("", |l| l.name.as_str());
                format!("{label} ({:.2}): ", run.weight(c, i))
            };
            text.push_str(&format!("{} {:.2}s", name(layer.state), layer.time));
            if let Some((from, _)) = layer.from {
                text.push_str(&format!(
                    " (from {}, {:.2}/{:.2}s)",
                    name(from),
                    layer.fade,
                    layer.fade_len
                ));
            }
            parts.push(text);
        }
        let mut params: Vec<String> = c
            .parameters
            .iter()
            .map(|p| {
                let v = run.params.get(&p.name).copied().unwrap_or(p.default);
                match p.kind {
                    ParameterKind::Bool | ParameterKind::Trigger => {
                        format!("{}={}", p.name, v != 0.0)
                    }
                    ParameterKind::Int => format!("{}={}", p.name, v.round()),
                    ParameterKind::Float => format!("{}={v:.2}", p.name),
                }
            })
            .collect();
        params.sort();
        if !params.is_empty() {
            parts.push(params.join(" "));
        }
        Some(parts.join("; "))
    }

    pub fn provide_animator(
        &mut self,
        guid: &str,
        controller: umbara_scene::animator::AnimatorController,
    ) {
        self.anims
            .borrow_mut()
            .controllers
            .insert(guid.to_owned(), controller);
    }

    /// The host couldn't load a clip or controller this runtime asked for: said once, and not
    /// asked for again (rather than read and fail every frame).
    pub fn missing_animation(&mut self, guid: &str, what: &str) {
        if self.anims.borrow_mut().missing.insert(guid.to_owned()) {
            self.logs.borrow_mut().push(LogLine {
                level: Level::Warning,
                text: format!("The {what} {guid} can't be loaded: its animations don't play"),
            });
        }
    }

    pub fn provide_animation_clip(
        &mut self,
        guid: &str,
        clip: umbara_scene::animation::AnimationClip,
    ) {
        self.anims.borrow_mut().clips.insert(guid.to_owned(), clip);
    }

    /// A UI button was clicked: its scripts' `on_click` runs in the next update.
    pub fn click(&mut self, id: EntityId) {
        self.ui_event(id, "on_click", UiArg::None);
    }

    /// Something happened to a UI element: its scripts' `callback` runs with `arg` in the next
    /// update.
    pub fn ui_event(&mut self, id: EntityId, callback: &'static str, arg: UiArg) {
        self.ui_events.push((id, callback, arg));
    }

    /// What scripts asked of the audio engine this frame (play, stop, one-shots…): for the
    /// host's `umbara_audio::Audio`.
    pub fn take_audio_commands(&mut self) -> Vec<umbara_scene::audio::AudioCommand> {
        std::mem::take(&mut self.audio.borrow_mut().commands)
    }

    /// The gamepads' vibrations scripts asked for since this was last asked, for the host to
    /// play (`umbara_runtime::Gamepads::rumble`).
    pub fn take_rumbles(&mut self) -> Vec<Rumble> {
        std::mem::take(&mut self.rumbles.borrow_mut())
    }

    /// Which entities' Audio Sources play now, as the audio engine says: what scripts read as
    /// `self.audio.is_playing`.
    /// Where each playing source is in its clip and how long the clip is (seconds), as the
    /// audio engine says: scripts read them as `time` and `length`.
    pub fn set_audio_times(&mut self, times: HashMap<EntityId, (f64, f64)>) {
        self.audio.borrow_mut().times = times;
    }

    pub fn set_audio_playing(&mut self, playing: std::collections::HashSet<EntityId>) {
        self.audio.borrow_mut().playing = playing;
    }

    /// The game's volume, as scripts set it (`Audio.volume`, 0 to 1).
    pub fn audio_volume(&self) -> f32 {
        self.audio.borrow().volume
    }

    /// Whether a solid collider on the layers in `mask` stands between `from` and `to`, but
    /// for those of the entities `skip` says: the physics world's answer to the audio engine's
    /// occlusion rays (`umbara_audio::Audio::occlude`).
    pub fn blocked(&self, from: Vec3, to: Vec3, mask: u32, skip: &dyn Fn(Entity) -> bool) -> bool {
        self.physics
            .try_borrow()
            .is_ok_and(|p| p.blocked(from, to, mask, skip))
    }

    /// What scripts want of the pointer (`Screen.cursor_locked`, `Screen.cursor_visible`).
    pub fn cursor(&self) -> Cursor {
        let get = self.api.get::<mlua::Function>("cursor").ok();
        get.and_then(|f| f.call::<(bool, bool)>(()).ok())
            .map_or_else(Cursor::default, |(locked, visible)| Cursor {
                locked,
                visible,
            })
    }

    /// Time's scale (`Time.time_scale`): 0 while the game is paused by its scripts.
    pub fn time_scale(&self) -> f32 {
        self.clock.borrow().time_scale as f32
    }

    /// The meshes colliders wait for (mesh shapes, fitting to a mesh): the host provides
    /// them with [`Runtime::provide_mesh`].
    pub fn wanted_meshes(&mut self) -> Vec<String> {
        self.physics.borrow_mut().wanted_meshes()
    }

    pub fn provide_mesh(&mut self, r: &str, mesh: std::sync::Arc<umbara_physics::MeshData>) {
        self.physics.borrow_mut().provide_mesh(r, mesh);
    }

    /// The navmesh the scene points at, if it isn't loaded yet (once): the host provides it
    /// with [`Runtime::provide_navmesh`].
    pub fn wanted_navmesh(&mut self, scene: &Scene) -> Option<String> {
        self.nav.borrow_mut().wanted(scene)
    }

    /// The navmesh's file's bytes (or why there are none).
    pub fn provide_navmesh(&mut self, guid: &str, bytes: Result<Vec<u8>, String>) {
        self.nav.borrow_mut().provide(guid, bytes);
    }

    /// The navigation as it plays (its mesh, its agents' paths), for the editor to draw.
    pub fn navigation(&self) -> std::cell::Ref<'_, navigation::Navigation> {
        self.nav.borrow()
    }

    /// Uses this navmesh (instead of the scene's bake).
    pub fn set_navmesh(&mut self, mesh: Option<umbara_nav::NavMesh>) {
        self.nav.borrow_mut().set_mesh(mesh);
    }

    /// The physics materials colliders name: the host provides them with
    /// [`Runtime::provide_physics_material`].
    pub fn wanted_physics_materials(&mut self) -> Vec<String> {
        self.physics.borrow_mut().wanted_materials()
    }

    pub fn provide_physics_material(
        &mut self,
        r: &str,
        material: umbara_scene::components::PhysicsMaterial,
    ) {
        self.physics.borrow_mut().provide_material(r, material);
    }

    /// How busy physics is.
    pub fn physics_stats(&self) -> umbara_physics::PhysicsStats {
        self.physics.borrow().stats()
    }

    /// The project's graphics settings, for `Graphics`.
    pub fn set_graphics(&mut self, g: &GraphicsSettings) {
        self.graphics_base = g.clone();
        self.post.default_guid = g.post_profile.0.clone();
        let set = match self.api.get::<mlua::Function>("set_graphics") {
            Ok(f) => f,
            Err(e) => {
                self.log(Level::Error, format!("Graphics: {e}"));
                return;
            }
        };
        if let Err(e) = graphics_table(&self.lua, g).and_then(|t| set.call::<()>(t)) {
            self.log(Level::Error, format!("Graphics: {e}"));
        }
    }

    /// The graphics settings, if scripts changed them since the last call.
    pub fn take_graphics(&mut self) -> Option<GraphicsSettings> {
        let take = self.api.get::<mlua::Function>("take_graphics").ok()?;
        let t: Option<Table> = take.call(()).ok()?;
        Some(graphics_from_table(&t?, &self.graphics_base))
    }

    /// The project's 32 layer names (empty: unnamed), for `Layers.name` and `Layers.index`.
    pub fn set_layers(&mut self, names: &[String]) {
        let set = self.api.get::<mlua::Function>("set_layer_names");
        if let Ok(f) = set {
            let _ = f.call::<()>(names.to_vec());
        }
    }

    /// The project's input actions (its `.uinput`), keeping the bindings players changed.
    pub fn set_input_actions(&mut self, asset: InputActions) {
        let overrides = self.actions.borrow().overrides().clone();
        let mut state = ActionsState::new(asset);
        state.set_overrides(overrides);
        *self.actions.borrow_mut() = state;
    }

    /// The bindings players changed (`Input.rebind`), to keep between sessions.
    pub fn binding_overrides(&self) -> std::collections::BTreeMap<String, String> {
        self.actions.borrow().overrides().clone()
    }

    pub fn set_binding_overrides(&mut self, o: std::collections::BTreeMap<String, String>) {
        self.actions.borrow_mut().set_overrides(o);
    }

    /// Whether players changed bindings since the last call.
    pub fn take_bindings_changed(&mut self) -> bool {
        self.actions.borrow_mut().take_overrides_changed()
    }

    /// Game time so far, in seconds (scaled by `Time.time_scale`).
    pub fn time(&self) -> f64 {
        self.time
    }

    /// The game's scripts no entity has yet, compiled (not run) for `add_component` to add
    /// by name: run, and their class known, the first time one is added. (Those that don't
    /// compile are left out: the scene's own are told when they load.)
    fn know_scripts(&self, source: &dyn ScriptSource) {
        let Ok(lazy) = self.api.get::<Function>("set_lazy_class") else {
            return;
        };
        let know: Option<Function> = self.api.get("know_name").ok();
        for (guid, code) in source.scripts() {
            if wasm::is_module(&code.code) {
                // Known by name (get_component finds them), run by the WebAssembly side.
                if let Some(k) = &know {
                    let _ = k.call::<()>(class_name(&code.name));
                }
                continue;
            }
            if self.classes.contains_key(&guid) {
                continue;
            }
            if let Ok(f) = compile_class(&self.lua, &self.api, &code.code, &code.name) {
                let _ = lazy.call::<()>((class_name(&code.name), guid, f));
            }
        }
    }

    /// Makes `class` known to the Lua side, for `add_component`.
    fn register_class(&self, guid: &str, chunk: &str, class: &Table) {
        if let Ok(f) = self.api.get::<Function>("register_class") {
            let _ = f.call::<()>((class_name(chunk), guid, class.clone()));
        }
    }

    fn class(&mut self, guid: &str, source: &dyn ScriptSource) -> Result<Table, String> {
        if let Some(c) = self.classes.get(guid) {
            return c.as_ref().map(|c| c.table.clone()).map_err(Clone::clone);
        }
        self.arm();
        let loaded = source.script(guid).and_then(|code| {
            load_class(&self.lua, &self.api, &code.code, &code.name).map(|table| Class {
                table,
                modified: code
                    .file
                    .as_ref()
                    .and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok()),
                file: code.file,
                name: code.name,
            })
        });
        let result = loaded
            .as_ref()
            .map(|c| c.table.clone())
            .map_err(Clone::clone);
        if let Ok(c) = &loaded {
            self.register_class(guid, &c.name, &c.table);
            for w in lifecycle_taken(&c.table, &c.name) {
                self.log(Level::Warning, w);
            }
        }
        self.classes.insert(guid.to_owned(), loaded);
        result
    }

    /// Runs a generator: a script that isn't on an entity, run once from its first line (what
    /// `umbara-cli generate` runs to make a project's models and textures). It gets `args` (a
    /// table, as `...`), may `require` the scripts beside it, and has `budget` to finish. What
    /// it logged is in [`Runtime::take_logs`].
    pub fn run_generator(
        &mut self,
        scene: &mut Scene,
        path: &Path,
        args: &[(String, String)],
        budget: Duration,
    ) -> Result<(), String> {
        let code = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.modules.borrow_mut().disk = path.parent().map(Path::to_owned);
        let table = self.lua.create_table().map_err(|e| e.to_string())?;
        for (k, v) in args {
            table
                .set(k.as_str(), v.as_str())
                .map_err(|e| e.to_string())?;
        }
        *self.deadline.borrow_mut() = Instant::now() + budget;
        let function =
            compile_class(&self.lua, &self.api, &code, &name).map_err(|e| e.to_string())?;
        // As a frame of no time: the scene's functions (logging among them) are there.
        let input = Input::default();
        let frame = bindings::Frame {
            scene: RefCell::new(scene),
            input: &input,
            actions: &self.actions,
            logs: self.logs.clone(),
            prefabs: &self.prefabs,
            spawned: RefCell::new(Vec::new()),
            destroy: &self.destroy,
            clock: &self.clock,
            time: self.time,
            physics: &self.physics,
            audio: &self.audio,
            rumbles: &self.rumbles,
            warned: &self.warned,
            post: &self.post,
            anims: &self.anims,
            nav: &self.nav,
            dt: std::cell::Cell::new(0.0),
            api: &self.api,
            removed: RefCell::new(Vec::new()),
        };
        let engine = &self.engine;
        let result = self
            .frame_slot
            .run(&frame, || {
                for k in ["dt", "unscaled_dt", "time", "unscaled_time", "frame"] {
                    engine.set(k, 0.0)?;
                }
                engine.set("time_scale", 1.0)?;
                engine.set("fixed_dt", self.clock.borrow().fixed_dt)?;
                function.call::<Value>(table)
            })
            .map(|_| ())
            .map_err(|e| e.to_string());
        self.arm();
        result
    }

    /// Runs a piece of Luau in the game as it is now (an agent's question), with the scene's
    /// functions there as in a script's update: what it returns, as text (`nil` for nothing;
    /// several values comma-separated), or its error. An expression is enough:
    /// `Scene.find("Player").position` returns that. What it logs goes with the game's logs
    /// ([`Runtime::take_logs`]); what it instantiates gets its scripts, as in a frame.
    pub fn eval(&mut self, scene: &mut Scene, code: &str) -> Result<String, String> {
        let function = compile_class(
            &self.lua,
            &self.api,
            format!("return {code}").as_bytes(),
            "eval",
        )
        .or_else(|_| compile_class(&self.lua, &self.api, code.as_bytes(), "eval"))
        .map_err(|e| e.to_string())?;
        let input = Input::default();
        let frame = bindings::Frame {
            scene: RefCell::new(scene),
            input: &input,
            actions: &self.actions,
            logs: self.logs.clone(),
            prefabs: &self.prefabs,
            spawned: RefCell::new(Vec::new()),
            destroy: &self.destroy,
            clock: &self.clock,
            time: self.time,
            physics: &self.physics,
            audio: &self.audio,
            rumbles: &self.rumbles,
            warned: &self.warned,
            post: &self.post,
            anims: &self.anims,
            nav: &self.nav,
            dt: std::cell::Cell::new(0.0),
            api: &self.api,
            removed: RefCell::new(Vec::new()),
        };
        self.arm();
        let lua = &self.lua;
        let result = self
            .frame_slot
            .run(&frame, || -> mlua::Result<String> {
                let values = function.call::<mlua::MultiValue>(())?;
                Ok(describe_values(lua, &values))
            })
            .map_err(|e| e.to_string());
        let spawned = frame.spawned.into_inner();
        let removed = frame.removed.into_inner();
        let scene = frame.scene.into_inner();
        self.after_scripts(scene, spawned, removed);
        result
    }

    /// A fresh budget for the script code about to run (each call has the whole of it).
    fn arm(&self) {
        *self.deadline.borrow_mut() = Instant::now() + BUDGET;
    }

    fn log(&self, level: Level, text: impl Into<String>) {
        self.logs.borrow_mut().push(LogLine {
            level,
            text: text.into(),
        });
    }

    /// What scripts logged (and their errors) since the last call.
    /// The interface as it is this frame (before [`Runtime::update`]): what has the focus,
    /// what's under the pointer, whether the pointer is over it.
    pub fn set_ui_view(
        &mut self,
        focused: Option<EntityId>,
        hovered: Option<EntityId>,
        over_ui: bool,
    ) {
        let mut v = self.ui_view.borrow_mut();
        v.focused = focused;
        v.hovered = hovered;
        v.over_ui = over_ui;
    }

    /// The focus scripts set (`UI.focus`) since the last call: an element, or none.
    pub fn take_focus_request(&mut self) -> Option<Option<EntityId>> {
        self.ui_view.borrow_mut().focus_request.take()
    }

    /// The lines scripts drew with `Debug` that are still to show (those of the last frame,
    /// and those drawn to last longer).
    pub fn debug_lines(&self) -> Vec<DebugLine> {
        self.debug.borrow().current()
    }

    /// The application's state (what the host says, what scripts asked), to carry to the
    /// next scene's runtime with [`Runtime::set_app`].
    pub fn app(&self) -> app::AppState {
        self.app.borrow().clone()
    }

    pub fn set_app(&mut self, state: app::AppState) {
        *self.app.borrow_mut() = state;
    }

    /// What the game is and where it runs.
    pub fn set_app_info(&mut self, info: app::AppInfo) {
        self.app.borrow_mut().info = info;
    }

    /// The window as it is now (each frame).
    pub fn set_window(&mut self, window: app::WindowInfo) {
        self.app.borrow_mut().window = window;
    }

    /// What scripts asked of the window since the last call (full screen, a size).
    pub fn take_window_request(&mut self) -> Option<app::WindowRequest> {
        let r = std::mem::take(&mut self.app.borrow_mut().request);
        (r != app::WindowRequest::default()).then_some(r)
    }

    /// `App.quit()` was called: the host should stop the game (calling [`Runtime::quit`]).
    pub fn quit_requested(&self) -> bool {
        self.app.borrow().quit
    }

    /// The frame rate scripts asked for (`App.target_fps`), if any.
    pub fn target_fps(&self) -> Option<f64> {
        let fps = self.app.borrow().target_fps;
        (fps > 0.0).then_some(fps)
    }

    /// The window gained or lost focus, or was minimized or brought back: scripts hear it
    /// at the start of the next frame (once per change).
    pub fn app_event(&mut self, e: app::AppEvent) {
        let mut s = self.app.borrow_mut();
        let changed = match e {
            app::AppEvent::Focus(f) => std::mem::replace(&mut s.focused, f) != f,
            app::AppEvent::Pause(p) => std::mem::replace(&mut s.paused, p) != p,
        };
        drop(s);
        if changed {
            self.app_events.push(e);
        }
    }

    /// The game stops: scripts' `on_application_quit` runs (nothing else does), and what they
    /// saved is written.
    pub fn quit(&mut self, scene: &mut Scene) {
        self.quitting = true;
        self.update_frame(scene, 0.0, &Input::default(), None);
        if let Err(e) = self.write_saves() {
            self.log(Level::Error, e);
        }
    }

    /// Gives scripts the saves to read and write (`Save`); those they had are written.
    /// Where `Http` and `Net` go (the system's sockets unless given another: a browser's).
    pub fn set_net_host(&mut self, host: Box<dyn net::NetHost>) {
        self.net.borrow_mut().set_host(host);
    }

    /// The web page the game runs in, for `Page` (none unless given one: the web player's).
    pub fn set_page_host(&mut self, host: Box<dyn page::PageHost>) {
        self.page.borrow_mut().set_host(host);
    }

    pub fn set_saves(&mut self, mut saves: save::Saves) {
        for text in saves.take_problems() {
            self.log(Level::Warning, text);
        }
        *self.saves.borrow_mut() = saves;
    }

    /// Writes what scripts saved and hasn't been written yet.
    pub fn write_saves(&self) -> Result<(), String> {
        self.saves.borrow_mut().write()
    }

    /// The scripts' saves, to give the next scene's runtime (scripts are left saves in memory).
    pub fn take_saves(&mut self) -> save::Saves {
        std::mem::take(&mut *self.saves.borrow_mut())
    }

    pub fn take_logs(&mut self) -> Vec<LogLine> {
        std::mem::take(&mut *self.logs.borrow_mut())
    }

    /// Reloads scripts whose file changed; their instances keep their fields and pick up the
    /// new functions. Returns the files reloaded.
    pub fn hot_reload(&mut self) -> Vec<PathBuf> {
        let mut reloaded = self.wasm.hot_reload();
        let guids: Vec<String> = self.classes.keys().cloned().collect();
        for guid in guids {
            let Some(Ok(class)) = self.classes.get(&guid) else {
                continue;
            };
            let Some(path) = class.file.clone() else {
                continue;
            };
            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            if modified == class.modified {
                continue;
            }
            let name = class.name.clone();
            // A visual script: its Luau (or what's wrong with it, as a script's error).
            let code = visual::source_of(&path, std::fs::read(&path).unwrap_or_default())
                .map_err(|e| format!("{name}: {e}"));
            self.arm();
            match code.and_then(|code| load_class(&self.lua, &self.api, &code, &name)) {
                Ok(table) => {
                    self.register_class(&guid, &name, &table);
                    for w in lifecycle_taken(&table, &name) {
                        self.log(Level::Warning, w);
                    }
                    let rebind: Option<Function> = self.api.get("rebind").ok();
                    for inst in self.instances.iter_mut().filter(|i| i.guid == guid) {
                        if let Some(f) = &rebind {
                            let _ = f.call::<()>((inst.table.clone(), table.clone()));
                        }
                        inst.class = Some(table.clone());
                        inst.failed = false;
                    }
                    self.classes.insert(
                        guid,
                        Ok(Class {
                            table,
                            name,
                            file: Some(path.clone()),
                            modified,
                        }),
                    );
                    reloaded.push(path);
                }
                Err(e) => {
                    self.log(Level::Error, e);
                    if let Some(Ok(c)) = self.classes.get_mut(&guid) {
                        c.modified = modified;
                    }
                }
            }
        }
        reloaded
    }

    /// Runs one frame of `dt` real seconds: the lifecycle functions in order, the
    /// coroutines, and the destroys that came due. Deterministic (Project Settings), the
    /// frame is run as the fixed steps it holds, each a whole frame of the game of the fixed
    /// length (none when it's shorter than one: its input waits for the next).
    pub fn update(&mut self, scene: &mut Scene, dt: f32, input: &Input) {
        if self.debugging {
            debugger::sync(&self.lua);
        }
        // Gamepads inside the project's dead zones at rest, for actions and scripts alike.
        let zoned;
        let input = if input.gamepads.is_empty() {
            input
        } else {
            let mut i = input.clone();
            self.actions.borrow().asset().dead_zones.apply(&mut i);
            zoned = i;
            &zoned
        };
        let clock = *self.clock.borrow();
        // Paused (time scale 0), there's nothing to step: the frame runs as it is.
        if !self.lockstep() || clock.time_scale <= 0.0 {
            self.update_frame(scene, dt, input, None);
            return;
        }
        let mut merged = self.lockstep_input.take().unwrap_or_default();
        merge_input(&mut merged, input);
        self.lockstep_left += f64::from(dt) * clock.time_scale;
        let max_steps = self
            .physics
            .borrow()
            .settings()
            .max_steps_per_frame
            .clamp(1, 32);
        let mut ran = 0;
        while self.lockstep_left >= clock.fixed_dt && ran < max_steps {
            self.lockstep_left -= clock.fixed_dt;
            self.update_frame(scene, 0.0, &merged, Some(clock.fixed_dt));
            ran += 1;
            // What only lasts a moment was the first step's.
            merged.pressed.clear();
            merged.released.clear();
            merged.mouse_delta = [0.0; 2];
            merged.wheel = 0.0;
            merged.text.clear();
        }
        // Far behind (a long pause): don't try to catch up.
        self.lockstep_left = self.lockstep_left.min(clock.fixed_dt);
        if ran == 0 {
            self.lockstep_input = Some(merged);
        }
    }

    /// One frame: of `dt` real seconds, or (`step`) of exactly that much game time, with one
    /// fixed update.
    fn update_frame(&mut self, scene: &mut Scene, dt: f32, input: &Input, step: Option<f64>) {
        use umbara_assets::profile;
        let _frame_scope = profile::scope("Game");
        let clock = *self.clock.borrow();
        let (dt, unscaled) = match step {
            Some(s) => (s, s / clock.time_scale.max(1e-9)),
            None => (f64::from(dt) * clock.time_scale, f64::from(dt)),
        };
        // A frame only for the game's end or a scene's: time doesn't go on.
        let special = self.quitting || self.leaving.is_some();
        let (dt, unscaled) = if special { (0.0, 0.0) } else { (dt, unscaled) };
        self.time += dt;
        self.unscaled_time += unscaled;
        if !special {
            self.frame += 1;
        }
        self.debug
            .borrow_mut()
            .expire(self.frame, self.unscaled_time);
        let mut steps = 0;
        if special {
        } else if step.is_some() {
            steps = 1;
        } else {
            self.fixed_left += dt;
            let max_steps = self
                .physics
                .borrow()
                .settings()
                .max_steps_per_frame
                .clamp(1, 32);
            while self.fixed_left >= clock.fixed_dt && steps < max_steps {
                self.fixed_left -= clock.fixed_dt;
                steps += 1;
            }
            // Far behind (a long pause): don't try to catch up.
            self.fixed_left = self.fixed_left.min(clock.fixed_dt);
        }
        // Bodies are drawn between the last two steps, as far as the frame is past the last.
        let alpha = if clock.fixed_dt > 0.0 && step.is_none() {
            (self.fixed_left / clock.fixed_dt) as f32
        } else {
            1.0
        };
        // The engine's own Luau before the first script call has a budget too.
        self.arm();
        // Leaving a scene, the actions stay as they are: what's held is still held in the next
        // scene (not let go and pressed again).
        let input_events = if self.leaving.is_some() {
            Vec::new()
        } else {
            self.actions
                .borrow_mut()
                .update(input, dt_unscaled_f32(unscaled));
            self.actions.borrow().events().to_vec()
        };
        self.wasm
            .begin_frame(self.time, self.frame, input, &self.actions.borrow());
        let wasm = &mut self.wasm;

        let frame = bindings::Frame {
            scene: RefCell::new(scene),
            input,
            actions: &self.actions,
            logs: self.logs.clone(),
            prefabs: &self.prefabs,
            spawned: RefCell::new(Vec::new()),
            destroy: &self.destroy,
            clock: &self.clock,
            time: self.time,
            physics: &self.physics,
            audio: &self.audio,
            rumbles: &self.rumbles,
            warned: &self.warned,
            post: &self.post,
            anims: &self.anims,
            nav: &self.nav,
            dt: std::cell::Cell::new(dt as f32),
            api: &self.api,
            removed: RefCell::new(Vec::new()),
        };
        let engine = &self.engine;
        let api = &self.api;
        let instances = &mut self.instances;
        let logs = &self.logs;
        let (time, unscaled_time, frame_no) = (self.time, self.unscaled_time, self.frame);
        let ui_events = std::mem::take(&mut self.ui_events);
        let app_events = std::mem::take(&mut self.app_events);
        let quitting = self.quitting;
        let leaving = self.leaving.clone();
        let lua_state = &self.lua;
        // Every call into a script has the whole budget: one that runs away is stopped, not
        // the ones after it.
        let deadline = self.deadline.clone();
        let arm = move || *deadline.borrow_mut() = Instant::now() + BUDGET;
        // Debugged: callbacks stop where their errors are raised.
        let trap = if self.debugging {
            debugger::trap_of(&self.lua)
        } else {
            None
        };
        let callback = |inst: &Instance, name: &str| callback(trap.as_ref(), inst, name);
        let result = self.frame_slot.run(&frame, || -> mlua::Result<()> {
            engine.set("dt", dt)?;
            frame.dt.set(dt as f32);
            engine.set("unscaled_dt", unscaled)?;
            engine.set("time", time)?;
            engine.set("unscaled_time", unscaled_time)?;
            engine.set("frame", frame_no as f64)?;
            engine.set("time_scale", clock.time_scale)?;
            engine.set("fixed_dt", clock.fixed_dt)?;
            let fail = |inst: &mut Instance, e: mlua::Error| {
                inst.failed = true;
                logs.borrow_mut().push(LogLine {
                    level: Level::Error,
                    text: e.to_string(),
                });
            };
            let call = |inst: &mut Instance, name: &str, arg: Option<f64>| {
                if inst.failed {
                    return;
                }
                let run = || -> mlua::Result<()> {
                    if let Some(f) = callback(inst, name)? {
                        arm();
                        match arg {
                            Some(a) => f.call::<()>((inst.table.clone(), a))?,
                            None => f.call::<()>(inst.table.clone())?,
                        }
                    }
                    Ok(())
                };
                if let Err(e) = run() {
                    fail(inst, e);
                }
            };

            // Leaving the scene: what doesn't live on hears it, and nothing else runs.
            if let Some(ids) = &leaving {
                for inst in instances.iter_mut().filter(|i| ids.contains(&i.entity)) {
                    if inst.enabled {
                        inst.enabled = false;
                        call(inst, "on_disable", None);
                    }
                    if inst.awoken {
                        call(inst, "on_destroy", None);
                    }
                    inst.failed = true;
                }
                return Ok(());
            }
            // init, on_enable, on_disable: as the entity and the script are now.
            let starting = profile::scope("Scripts: Init & Start");
            for inst in instances.iter_mut() {
                let (active, runs) = {
                    let s = frame.scene.borrow();
                    match s.entity(inst.entity) {
                        Some(e) => {
                            let active = s.active_in_hierarchy(e);
                            (active, active && slot_enabled(&s, e, inst.slot))
                        }
                        None => (false, false),
                    }
                };
                if active && !inst.awoken {
                    inst.awoken = true;
                    call(inst, "init", None);
                }
                if runs && !inst.enabled {
                    inst.enabled = true;
                    call(inst, "on_enable", None);
                } else if !runs && inst.enabled {
                    inst.enabled = false;
                    call(inst, "on_disable", None);
                }
            }
            for inst in instances.iter_mut().filter(|i| i.enabled && !i.started) {
                inst.started = true;
                call(inst, "start", None);
            }
            wasm.start(&mut frame.scene.borrow_mut());
            frame
                .destroy
                .borrow_mut()
                .extend(wasm.take_destroys().into_iter().map(|id| (id, frame.time)));
            drop(starting);
            // Input callbacks (Input.on, self:on_input), before the frame's updates.
            if !input_events.is_empty() {
                let list = self.lua.create_table()?;
                for (i, ev) in input_events.iter().enumerate() {
                    let t = self.lua.create_table()?;
                    match ev {
                        InputEvent::Action {
                            action,
                            phase,
                            player,
                            value,
                            kind,
                        } => {
                            t.set("action", action.as_str())?;
                            t.set(
                                "phase",
                                match phase {
                                    EventPhase::Started => "started",
                                    EventPhase::Performed => "performed",
                                    EventPhase::Canceled => "canceled",
                                },
                            )?;
                            t.set("player", *player + 1)?;
                            t.set("x", value.x)?;
                            t.set("y", value.y)?;
                            t.set(
                                "kind",
                                match kind {
                                    ActionKind::Button => "button",
                                    ActionKind::Axis => "axis",
                                    ActionKind::Vector2 => "vector",
                                },
                            )?;
                        }
                        InputEvent::Rebound { action, path } => {
                            t.set("action", action.as_str())?;
                            t.set("phase", "rebound")?;
                            t.set("path", path.clone())?;
                        }
                    }
                    list.set(i + 1, t)?;
                }
                arm();
                api.get::<Function>("dispatch_input")?.call::<()>(list)?;
            }
            // What the network did: answers, messages, connections opened and closed.
            {
                let _s = profile::scope("Scripts: Network");
                arm();
                api.get::<Function>("dispatch_net")?.call::<()>(())?;
            }
            // What the page sent, and its answers to calls.
            {
                let _s = profile::scope("Scripts: Page");
                arm();
                api.get::<Function>("dispatch_page")?.call::<()>(())?;
            }
            engine.set("dt", clock.fixed_dt)?;
            frame.dt.set(clock.fixed_dt as f32);
            let collision: Function = api.get("collision")?;
            let entity_ref: Function = api.get("entity_ref")?;
            if steps > 0 {
                // Fixed updates measure where the bodies are, not where they were drawn.
                frame
                    .physics
                    .borrow_mut()
                    .unsmooth(&mut frame.scene.borrow_mut());
            }
            for _ in 0..steps {
                {
                    let _s = profile::scope("Scripts: Fixed Update");
                    for inst in instances.iter_mut().filter(|i| i.enabled) {
                        call(inst, "physics_update", Some(clock.fixed_dt));
                    }
                    wasm.physics_update(&mut frame.scene.borrow_mut(), clock.fixed_dt as f32);
                    frame
                        .destroy
                        .borrow_mut()
                        .extend(wasm.take_destroys().into_iter().map(|id| (id, frame.time)));
                }
                // Physics, then what touched what.
                let contacts = {
                    let _s = profile::scope("Physics");
                    let mut s = frame.scene.borrow_mut();
                    let mut p = frame.physics.borrow_mut();
                    {
                        let _s = profile::scope("Physics: Sync");
                        p.sync(&s);
                    }
                    for text in p.take_problems() {
                        frame.logs.borrow_mut().push(LogLine {
                            level: Level::Warning,
                            text,
                        });
                    }
                    let contacts = {
                        let _s = profile::scope("Physics: Step");
                        p.step(&mut s, clock.fixed_dt as f32)
                    };
                    let broken = p
                        .take_broken_joints()
                        .into_iter()
                        .map(|b| (s.id(b.entity), b))
                        .collect::<Vec<_>>();
                    let contacts = contacts
                        .into_iter()
                        .map(|c| (s.id(c.entity), s.id(c.other), c))
                        .collect::<Vec<_>>();
                    (contacts, broken)
                };
                let (contacts, broken) = contacts;
                // Joints that broke, to their entity's scripts.
                for (id, b) in broken {
                    for inst in instances
                        .iter_mut()
                        .filter(|i| i.enabled && !i.failed && i.entity == id)
                    {
                        let run = || -> mlua::Result<()> {
                            if let Some(func) = callback(inst, "on_joint_break")? {
                                arm();
                                func.call::<()>((
                                    inst.table.clone(),
                                    f64::from(b.force),
                                    f64::from(b.torque),
                                ))?;
                            }
                            Ok(())
                        };
                        if let Err(e) = run() {
                            fail(inst, e);
                        }
                    }
                }
                // Each entity's scripts, found once (not every script per contact): touching
                // things report every step, both ways.
                let mut by_entity: HashMap<EntityId, Vec<usize>> = HashMap::new();
                if !contacts.is_empty() {
                    for (i, inst) in instances.iter().enumerate() {
                        by_entity.entry(inst.entity).or_default().push(i);
                    }
                }
                for (id, other, c) in contacts {
                    use umbara_physics::ContactPhase;
                    let name = match (c.trigger, c.phase) {
                        (false, ContactPhase::Enter) => "on_collision_enter",
                        (false, ContactPhase::Stay) => "on_collision_stay",
                        (false, ContactPhase::Exit) => "on_collision_exit",
                        (true, ContactPhase::Enter) => "on_trigger_enter",
                        (true, ContactPhase::Stay) => "on_trigger_stay",
                        (true, ContactPhase::Exit) => "on_trigger_exit",
                    };
                    for &i in by_entity.get(&id).map_or(&[][..], Vec::as_slice) {
                        let Some(inst) = instances.get_mut(i).filter(|i| i.enabled && !i.failed)
                        else {
                            continue;
                        };
                        let run = || -> mlua::Result<()> {
                            if let Some(func) = callback(inst, name)? {
                                let arg: Value = if c.trigger {
                                    entity_ref.call(other.0 as f64)?
                                } else {
                                    collision.call((
                                        other.0 as f64,
                                        to_lua_vec(c.point),
                                        to_lua_vec(c.normal),
                                        f64::from(c.impulse),
                                        to_lua_vec(c.relative_velocity),
                                    ))?
                                };
                                arm();
                                func.call::<()>((inst.table.clone(), arg))?;
                            }
                            Ok(())
                        };
                        if let Err(e) = run() {
                            fail(inst, e);
                        }
                    }
                }
            }
            // Bodies drawn between their last two steps: what updates see, and what's drawn.
            frame
                .physics
                .borrow_mut()
                .interpolate(&mut frame.scene.borrow_mut(), alpha);
            engine.set("dt", dt)?;
            frame.dt.set(dt as f32);
            // The application (focus, pause, quitting), to every script.
            let app_calls = app_events.iter().map(|e| match *e {
                app::AppEvent::Focus(f) => ("on_application_focus", Some(f)),
                app::AppEvent::Pause(p) => ("on_application_pause", Some(p)),
            });
            let quit_call = quitting.then_some(("on_application_quit", None));
            for (name, arg) in app_calls.chain(quit_call) {
                for inst in instances.iter_mut().filter(|i| i.enabled && !i.failed) {
                    let run = || -> mlua::Result<()> {
                        if let Some(f) = callback(inst, name)? {
                            arm();
                            match arg {
                                Some(b) => f.call::<()>((inst.table.clone(), b))?,
                                None => f.call::<()>(inst.table.clone())?,
                            }
                        }
                        Ok(())
                    };
                    if let Err(e) = run() {
                        fail(inst, e);
                    }
                }
            }
            if quitting {
                return Ok(());
            }
            // The interface: its elements' scripts hear what happened before the update.
            for (id, name, arg) in &ui_events {
                // The pointer's events go up to the first element whose scripts hear them.
                let mut id = *id;
                if name.starts_with("on_pointer") || name.ends_with("drag") {
                    let hears = |id: EntityId, instances: &[Instance]| {
                        instances.iter().any(|i| {
                            i.entity == id
                                && i.enabled
                                && !i.failed
                                && matches!(callback(i, name), Ok(Some(_)))
                        })
                    };
                    let s = frame.scene.borrow();
                    let mut at = s.entity(id);
                    while let Some(e) = at {
                        if hears(s.id(e), instances) {
                            id = s.id(e);
                            break;
                        }
                        at = s.parent(e);
                    }
                }
                let to_value = |arg: &UiArg| -> mlua::Result<Value> {
                    Ok(match arg {
                        UiArg::None => Value::Nil,
                        UiArg::Bool(b) => Value::Boolean(*b),
                        UiArg::Number(n) => Value::Number(*n),
                        UiArg::Text(t) => Value::String(lua_state.create_string(t)?),
                        UiArg::Pointer { x, y, dx, dy } => {
                            let t = lua_state.create_table()?;
                            t.set("position", to_lua_vec(Vec3::new(*x, *y, 0.0)))?;
                            t.set("delta", to_lua_vec(Vec3::new(*dx, *dy, 0.0)))?;
                            Value::Table(t)
                        }
                    })
                };
                for inst in instances
                    .iter_mut()
                    .filter(|i| i.enabled && !i.failed && i.entity == id)
                {
                    let run = || -> mlua::Result<()> {
                        if let Some(f) = callback(inst, name)? {
                            arm();
                            f.call::<()>((inst.table.clone(), to_value(arg)?))?;
                        }
                        Ok(())
                    };
                    if let Err(e) = run() {
                        fail(inst, e);
                    }
                }
                // Then the functions the Inspector set for this event, in order.
                let calls = {
                    let s = frame.scene.borrow();
                    s.entity(id).map_or_else(Vec::new, |e| {
                        umbara_scene::components::event_calls(&s, e, name)
                    })
                };
                for call in calls.iter().filter(|c| !c.function.trim().is_empty()) {
                    let target = if call.target.0 == 0 { id } else { call.target };
                    let script = call.script.guid();
                    for inst in instances.iter_mut().filter(|i| {
                        i.enabled
                            && !i.failed
                            && i.entity == target
                            && (script.is_empty() || i.guid == script)
                    }) {
                        let run = || -> mlua::Result<()> {
                            let Value::Function(f) =
                                inst.table.get::<Value>(call.function.trim())?
                            else {
                                return Ok(());
                            };
                            use umbara_scene::components::EventArgument as A;
                            let v = match call.argument {
                                A::None => Value::Nil,
                                A::EventValue => to_value(arg)?,
                                A::Bool => Value::Boolean(call.bool_value),
                                A::Number => Value::Number(f64::from(call.number_value)),
                                A::Text => {
                                    Value::String(lua_state.create_string(&call.text_value)?)
                                }
                            };
                            arm();
                            f.call::<()>((inst.table.clone(), v))
                        };
                        if let Err(e) = run() {
                            fail(inst, e);
                        }
                    }
                }
                // Then the function given when a script made the element (UI.button's
                // `on_click`…).
                arm();
                if let Ok(handler) = api.get::<Function>("ui_handler")
                    && let Err(e) = handler.call::<()>((id.0 as f64, *name, to_value(arg)?))
                {
                    logs.borrow_mut().push(LogLine {
                        level: Level::Error,
                        text: e.to_string(),
                    });
                }
            }
            let updating = profile::scope("Scripts: Update");
            for inst in instances.iter_mut().filter(|i| i.enabled) {
                call(inst, "update", Some(dt));
            }
            wasm.update(&mut frame.scene.borrow_mut(), dt as f32);
            frame
                .destroy
                .borrow_mut()
                .extend(wasm.take_destroys().into_iter().map(|id| (id, frame.time)));
            let step: Function = api.get("step_coroutines")?;
            for inst in instances.iter_mut().filter(|i| i.enabled && !i.failed) {
                arm();
                if let Err(e) = step.call::<()>(inst.table.clone()) {
                    fail(inst, e);
                }
            }
            drop(updating);
            // Navigation: agents walk where scripts sent them this frame.
            {
                let _s = profile::scope("Navigation");
                let mut nav = frame.nav.borrow_mut();
                nav.step(
                    &mut frame.scene.borrow_mut(),
                    &mut frame.physics.borrow_mut(),
                    dt as f32,
                );
                let problems = std::mem::take(&mut nav.problems);
                let events = std::mem::take(&mut nav.events);
                drop(nav);
                for text in problems {
                    logs.borrow_mut().push(LogLine {
                        level: Level::Warning,
                        text,
                    });
                }
                for ev in events {
                    let (agent, link, name) = match ev {
                        navigation::LinkEvent::Start { agent, link } => {
                            (agent, link, "on_nav_link_start")
                        }
                        navigation::LinkEvent::End { agent, link } => {
                            (agent, link, "on_nav_link_end")
                        }
                    };
                    let id = frame.scene.borrow().id(agent);
                    let entity_ref: Function = api.get("entity_ref")?;
                    for inst in instances
                        .iter_mut()
                        .filter(|i| i.enabled && !i.failed && i.entity == id)
                    {
                        let run = || -> mlua::Result<()> {
                            if let Some(func) = callback(inst, name)? {
                                let arg: Value = entity_ref.call(link as f64)?;
                                arm();
                                func.call::<()>((inst.table.clone(), arg))?;
                            }
                            Ok(())
                        };
                        if let Err(e) = run() {
                            fail(inst, e);
                        }
                    }
                }
            }
            // Particles, the frame on.
            {
                let _s = profile::scope("Particles");
                let gravity = frame.physics.borrow().settings().gravity;
                let stopped = umbara_scene::particles::step_all(
                    &mut frame.scene.borrow_mut(),
                    dt as f32,
                    gravity,
                );
                // Systems that ran their course (or were stopped) and have no particles left.
                let ids: Vec<EntityId> = {
                    let s = frame.scene.borrow();
                    stopped.into_iter().map(|e| s.id(e)).collect()
                };
                for id in ids {
                    for inst in instances
                        .iter_mut()
                        .filter(|i| i.enabled && !i.failed && i.entity == id)
                    {
                        call(inst, "on_particle_system_stopped", None);
                    }
                }
                // Trails, behind where their entities went this frame.
                umbara_scene::lines::step_trails(&mut frame.scene.borrow_mut(), dt as f32);
            }
            // Animations, after update and before post_update (which sees where they put
            // things).
            let animating = profile::scope("Animation");
            let told = frame.anims.borrow_mut().step(
                &mut frame.scene.borrow_mut(),
                dt as f32,
                unscaled as f32,
            );
            // Characters walked by their clips' root motion, as character controllers move.
            {
                let mut s = frame.scene.borrow_mut();
                let walked: Vec<(umbara_scene::Entity, glam::Vec3)> = s
                    .world()
                    .query::<(umbara_scene::Entity, &umbara_scene::rig::RootMotionDelta)>()
                    .iter()
                    .map(|(e, d)| (e, d.0))
                    .collect();
                for (e, motion) in walked {
                    let _ = s.remove::<umbara_scene::rig::RootMotionDelta>(e);
                    frame
                        .physics
                        .borrow_mut()
                        .move_character(&mut s, e, motion, dt as f32);
                }
            }
            drop(animating);
            // What they played past and the states they went through, to the entities'
            // scripts.
            for (id, ev) in told {
                use umbara_scene::animator::AnimatorEvent as E;
                let (name, a, b): (&str, Value, Value) = match &ev {
                    E::Clip(e) => (
                        "on_animation_event",
                        Value::String(lua_state.create_string(&e.name)?),
                        Value::String(lua_state.create_string(&e.value)?),
                    ),
                    E::Enter { layer, state } => (
                        "on_state_enter",
                        Value::String(lua_state.create_string(state)?),
                        Value::Number(*layer as f64),
                    ),
                    E::Exit { layer, state } => (
                        "on_state_exit",
                        Value::String(lua_state.create_string(state)?),
                        Value::Number(*layer as f64),
                    ),
                };
                for inst in instances
                    .iter_mut()
                    .filter(|i| i.enabled && !i.failed && i.entity == id)
                {
                    let run = || -> mlua::Result<()> {
                        if let Some(f) = callback(inst, name)? {
                            arm();
                            f.call::<()>((inst.table.clone(), a.clone(), b.clone()))?;
                        }
                        Ok(())
                    };
                    if let Err(e) = run() {
                        fail(inst, e);
                    }
                }
            }
            {
                let _s = profile::scope("Scripts: Late Update");
                for inst in instances.iter_mut().filter(|i| i.enabled) {
                    call(inst, "post_update", Some(dt));
                }
            }

            // Destroys that came due: OnDisable and OnDestroy, then the entities go.
            let due: Vec<EntityId> = {
                let mut q = frame.destroy.borrow_mut();
                let (due, later): (Vec<_>, Vec<_>) = q.drain(..).partition(|(_, at)| *at <= time);
                *q = later;
                due.into_iter().map(|(id, _)| id).collect()
            };
            let forget: Function = api.get("forget")?;
            for id in due {
                let ids: Vec<EntityId> = {
                    let s = frame.scene.borrow();
                    s.entity(id)
                        .map(|e| s.subtree(e).iter().map(|&x| s.id(x)).collect())
                        .unwrap_or_default()
                };
                for inst in instances.iter_mut().filter(|i| ids.contains(&i.entity)) {
                    if inst.enabled {
                        inst.enabled = false;
                        call(inst, "on_disable", None);
                    }
                    if inst.awoken {
                        call(inst, "on_destroy", None);
                    }
                    inst.failed = true;
                }
                wasm.destroyed(&mut frame.scene.borrow_mut(), &ids);
                let mut s = frame.scene.borrow_mut();
                if let Some(e) = s.entity(id) {
                    s.despawn(e);
                }
                for x in ids {
                    forget.call::<()>(x.0 as f64)?;
                }
            }
            // Scripts remove_component took off: they hear it, and go.
            let removed = frame.removed.borrow().clone();
            for (id, slot) in removed {
                for inst in instances
                    .iter_mut()
                    .filter(|i| i.entity == id && i.slot == slot)
                {
                    if inst.enabled {
                        inst.enabled = false;
                        call(inst, "on_disable", None);
                    }
                    if inst.awoken {
                        call(inst, "on_destroy", None);
                    }
                    inst.failed = true;
                }
            }
            Ok(())
        });
        if let Err(e) = result {
            self.log(Level::Error, e.to_string());
        }
        let spawned = frame.spawned.into_inner();
        let removed = frame.removed.into_inner();
        let scene = frame.scene.into_inner();
        self.after_scripts(scene, spawned, removed);
    }

    /// After script code ran (a frame, an evaluation): the instances of entities gone or of
    /// scripts removed dropped, and those of scripts `add_component` added or of what
    /// `Scene.instantiate` made started (they run from the next frame).
    fn after_scripts(
        &mut self,
        scene: &mut Scene,
        spawned: Vec<EntityId>,
        removed: Vec<(EntityId, usize)>,
    ) {
        // Gone, destroyed, or their script removed: no more calls.
        self.instances
            .retain(|i| scene.entity(i.entity).is_some() && !removed.contains(&(i.entity, i.slot)));
        self.wasm.retain(|id| scene.entity(id).is_some());
        self.arm();
        // Scripts add_component made: they run from the next frame.
        if let Ok(take) = self.api.get::<Function>("take_added")
            && let Ok(added) = take.call::<Table>(())
        {
            for entry in added.sequence_values::<Table>().flatten() {
                let (Ok(table), Ok(id), Ok(slot), Ok(guid)) = (
                    entry.get::<Table>("inst"),
                    entry.get::<f64>("id"),
                    entry.get::<usize>("slot"),
                    entry.get::<String>("guid"),
                ) else {
                    continue;
                };
                // Removed again the frame it was added.
                if table.raw_get::<bool>("__gone").unwrap_or(false) {
                    continue;
                }
                self.instances.push(Instance {
                    entity: EntityId(id as u64),
                    slot,
                    guid,
                    table,
                    class: entry.get::<Table>("class").ok(),
                    awoken: false,
                    enabled: false,
                    started: false,
                    failed: false,
                });
            }
        }
        // What Scene.instantiate made gets its scripts, which start next frame.
        let spawned: Vec<Entity> = spawned
            .into_iter()
            .filter_map(|id| scene.entity(id))
            .flat_map(|root| scene.subtree(root))
            .collect();
        if !spawned.is_empty() {
            self.add_instances(scene, spawned);
        }
    }

    /// How many script instances are running.
    pub fn instance_count(&self) -> usize {
        self.instances.iter().filter(|i| !i.failed).count() + self.wasm.count()
    }

    /// The fields of `entity`'s script in `slot` as it has them now (those its class
    /// declares, as the Inspector shows them): what the script changed shows while playing.
    /// Empty for an entity without that script (or one of WebAssembly).
    pub fn instance_fields(&self, entity: EntityId, slot: usize) -> Vec<(String, ScriptValue)> {
        let Some(inst) = self
            .instances
            .iter()
            .find(|i| i.entity == entity && i.slot == slot)
        else {
            return Vec::new();
        };
        let Some(Ok(class)) = self.classes.get(&inst.guid) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for pair in class.table.pairs::<Value, Value>() {
            let Ok((Value::String(k), declared)) = pair else {
                continue;
            };
            let k = k.to_string_lossy();
            if k.starts_with('_') {
                continue;
            }
            let Some(info) = field_from_lua(&k, &declared) else {
                continue;
            };
            let now: Value = inst.table.get(k.as_str()).unwrap_or(Value::Nil);
            if let Some(v) = lua_to_value(&now, &info.kind) {
                out.push((k, v));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Gives a field of `entity`'s script in `slot` a value (edited in the Inspector while
    /// playing): the script reads it from then on (its next update).
    pub fn set_instance_field(
        &mut self,
        entity: EntityId,
        slot: usize,
        name: &str,
        value: &ScriptValue,
    ) {
        let Some(inst) = self
            .instances
            .iter()
            .find(|i| i.entity == entity && i.slot == slot)
        else {
            return;
        };
        let set = value_to_lua(&self.lua, &self.api, value).and_then(|v| inst.table.set(name, v));
        if let Err(err) = set {
            self.log(Level::Error, format!("{name}: {err}"));
        }
    }
}

/// The function `inst` has for one of the engine's callbacks (`update`,
/// `on_collision_enter`…), as `inst[name]` finds it, but without running its metatable's
/// `__index` for the many names a class doesn't have: its own value, else its class's. (The
/// callbacks aren't among what every script can do, which `__index` looks at last.) A class
/// value that isn't a function goes the whole way, as a field's default does.
/// The function of an instance's script called `name`, if it has one (`trap`: wrapped in it).
fn callback(
    trap: Option<&Function>,
    inst: &Instance,
    name: &str,
) -> mlua::Result<Option<Function>> {
    let found = match (inst.table.raw_get::<Value>(name)?, &inst.class) {
        (Value::Nil, Some(class)) => match class.get::<Value>(name)? {
            Value::Nil => return Ok(None),
            Value::Function(f) => Value::Function(f),
            _ => inst.table.get::<Value>(name)?,
        },
        (Value::Nil, None) => inst.table.get::<Value>(name)?,
        (own, _) => own,
    };
    Ok(match (found, trap) {
        (Value::Function(f), Some(trap)) => Some(trap.call::<Function>(f)?),
        (Value::Function(f), None) => Some(f),
        _ => None,
    })
}

/// Whether the entity's script in `slot` is enabled (it runs while its entity is active too).
pub(crate) fn slot_enabled(s: &Scene, e: Entity, slot: usize) -> bool {
    s.world()
        .get::<&Scripts>(e)
        .is_ok_and(|sc| sc.slots.get(slot).is_some_and(|x| x.enabled))
}

/// `next`'s input over what came before it since the last step: what's held is as it is now,
/// presses, releases, movement and typing add up.
fn merge_input(acc: &mut Input, next: &Input) {
    let pressed = std::mem::take(&mut acc.pressed);
    let released = std::mem::take(&mut acc.released);
    let delta = acc.mouse_delta;
    let wheel = acc.wheel;
    let text = std::mem::take(&mut acc.text);
    *acc = next.clone();
    acc.pressed.extend(pressed);
    acc.released.extend(released);
    acc.mouse_delta = [
        delta[0] + next.mouse_delta[0],
        delta[1] + next.mouse_delta[1],
    ];
    acc.wheel += wheel;
    acc.text = text + &next.text;
}

fn dt_unscaled_f32(dt: f64) -> f32 {
    dt as f32
}

/// A script's name from its chunk name: `Scripts/Rotator.luau` → `Rotator`.
fn class_name(chunk: &str) -> String {
    let file = chunk.rsplit('/').next().unwrap_or(chunk);
    file.rsplit_once('.')
        .map_or(file, |(stem, _)| stem)
        .to_owned()
}

/// The entity's transform, for tests and callers that hold an [`Entity`].
pub fn transform_of(scene: &Scene, e: Entity) -> Transform {
    scene.transform(e)
}

/// `math`'s functions that call the platform's C library (whose results differ, in their
/// last bits, from one system to another) replaced by Rust's libm (the same everywhere), and
/// `vector.angle` with them: every game's scripts get them, so a game runs the same on every
/// platform when its determinism asks for it. `sqrt`, `floor`, arithmetic and the like are
/// exact everywhere already. (The `^` operator can't be: it's the VM's own call to C's `pow`;
/// `math.pow` is portable.)
fn portable_math(lua: &Lua) -> mlua::Result<()> {
    let math: Table = lua.globals().get("math")?;
    macro_rules! one {
        ($name:literal, $f:path) => {
            math.raw_set($name, lua.create_function(|_, x: f64| Ok($f(x)))?)?;
        };
    }
    one!("sin", libm::sin);
    one!("cos", libm::cos);
    one!("tan", libm::tan);
    one!("asin", libm::asin);
    one!("acos", libm::acos);
    one!("exp", libm::exp);
    one!("sinh", libm::sinh);
    one!("cosh", libm::cosh);
    one!("tanh", libm::tanh);
    one!("log10", libm::log10);
    math.raw_set(
        "atan",
        lua.create_function(|_, (y, x): (f64, Option<f64>)| {
            Ok(match x {
                Some(x) => libm::atan2(y, x),
                None => libm::atan(y),
            })
        })?,
    )?;
    math.raw_set(
        "atan2",
        lua.create_function(|_, (y, x): (f64, f64)| Ok(libm::atan2(y, x)))?,
    )?;
    math.raw_set(
        "log",
        lua.create_function(|_, (x, base): (f64, Option<f64>)| {
            Ok(match base {
                Some(2.0) => libm::log2(x),
                Some(10.0) => libm::log10(x),
                Some(b) => libm::log(x) / libm::log(b),
                None => libm::log(x),
            })
        })?,
    )?;
    math.raw_set(
        "pow",
        lua.create_function(|_, (x, y): (f64, f64)| Ok(libm::pow(x, y)))?,
    )?;
    if let Ok(vector) = lua.globals().get::<Table>("vector") {
        vector.raw_set(
            "angle",
            lua.create_function(|_, (a, b): (mlua::Vector, mlua::Vector)| {
                let (ax, ay, az) = (f64::from(a.x()), f64::from(a.y()), f64::from(a.z()));
                let (bx, by, bz) = (f64::from(b.x()), f64::from(b.y()), f64::from(b.z()));
                let cross = [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx];
                let c = libm::sqrt(cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]);
                Ok(libm::atan2(c, ax * bx + ay * by + az * bz))
            })?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_scene::SceneData;
    use umbara_scene::components::{Light, MeshRenderer, ScriptRef, ScriptSlot};

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let p = dir.join(name);
        let _ = std::fs::write(&p, text);
        p
    }

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("umbara-script-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    const MOVER: &str = r#"--!strict
local Mover = GameScript()
Mover.speed = 2
Mover.label = "mover"
Mover.enabled = true

function Mover:start()
    Log.info("start", self.entity.name)
end

function Mover:update(dt: number)
    self.transform:translate(vector.create(self.speed * dt, 0, 0))
    if Input.key("space") then
        self.transform.position = vector.create(0, 10, 0)
    end
end

return Mover
"#;

    #[test]
    fn fields_are_listed_in_file_order() {
        let dir = temp("fields");
        let path = write(&dir, "mover.luau", MOVER);
        let fields = script_fields(&path);
        let Ok(fields) = fields else {
            unreachable!("{:?}", fields.err());
        };
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["speed", "label", "enabled"]);
        assert_eq!(fields[0].default, ScriptValue::Number(2.0));
    }

    /// Transforms read and written from a script many times: what it reads (local, in the
    /// world's space, its directions) and where writes leave things, as numbers to compare
    /// across changes, and how long it takes (`cargo test --release -p umbara_script
    /// transform_access -- --ignored --nocapture`).
    #[test]
    #[ignore = "a measurement"]
    fn transform_access_is_measured() {
        let dir = temp("transform-bench");
        let path = write(
            &dir,
            "bench.luau",
            r#"--!strict
local Bench = GameScript()
function Bench:update(dt: number)
    local t = self.transform
    local sum = 0
    local clock = os.clock()
    for i = 1, 100000 do
        local p = t.position
        local r = t.rotation
        local s = t.scale
        local w = t.world_position
        local f = t.forward
        local q = t.world_quaternion
        sum += p.x + r.y + s.z + w.x + w.y + f.z + q.w
        t.position = vector.create(i % 7, 1, 2)
        t.rotation = vector.create(10, i % 90, 0)
        if i % 10 == 0 then
            t.world_position = vector.create(1, i % 5, 3)
            t.world_rotation = vector.create(0, i % 45, 5)
        end
    end
    local w = t.world_position
    Log.info(string.format("sum %.9g at %.9g %.9g %.9g in %.1f ms", sum, w.x, w.y, w.z, (os.clock() - clock) * 1000))
end
return Bench
"#,
        );
        let mut scene = Scene::new("t");
        let root = scene.spawn("Root", None);
        scene.set_transform(
            root,
            Transform {
                position: Vec3::new(1.0, 2.0, 3.0),
                rotation: Quat::from_rotation_y(0.7) * Quat::from_rotation_x(0.2),
                scale: Vec3::splat(1.5),
            },
        );
        let e = scene.spawn("Bench", Some(root));
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("b"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..3 {
            rt.update(&mut scene, 0.1, &Input::default());
            for l in rt.take_logs() {
                println!("{}", l.text);
            }
        }
        // Luau alone (no engine calls), interpreted and compiled to machine code.
        #[cfg(not(target_arch = "wasm32"))]
        for jit in [false, true] {
            let lua = Lua::new();
            lua.enable_jit(jit);
            let code = "--!native
local function f(n: number): number local s = 0 for i = 1, n do                         s += (i * 0.5) % 3 + i // 7 end return s end return f(20000000)";
            let Ok(f) = lua.load(code).into_function() else {
                unreachable!("compiles")
            };
            let t = std::time::Instant::now();
            let sum: f64 = f.call(()).unwrap_or(f64::NAN);
            println!(
                "pure Luau, {}: {:.1} ms ({sum:.3})",
                if jit { "native" } else { "interpreted" },
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
        // A frame's own cost: 200 scripts that do nothing much.
        let quiet = write(
            &dir,
            "quiet.luau",
            "--!strict\nlocal Q = GameScript()\nfunction Q:update(dt: number)\nend\nreturn Q\n",
        );
        let mut scene = Scene::new("t");
        for _ in 0..200 {
            let e = scene.spawn("Quiet", None);
            scene.insert(
                e,
                Scripts {
                    slots: vec![ScriptSlot::new(ScriptRef::new("q"))],
                },
            );
        }
        let source = |_: &str| ScriptCode::read(&quiet, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..20 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        }
        let t = std::time::Instant::now();
        let frames = 2000;
        umbara_assets::profile::set_recording(true);
        let mut scopes: Vec<(String, f64)> = Vec::new();
        for _ in 0..frames {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
            if let Some(f) = umbara_assets::profile::end_frame() {
                for sc in &f.scopes {
                    match scopes.iter_mut().find(|(n, _)| n == sc.name) {
                        Some(x) => x.1 += f64::from(sc.ms),
                        None => scopes.push((sc.name.to_owned(), f64::from(sc.ms))),
                    }
                }
            }
        }
        umbara_assets::profile::set_recording(false);
        for (n, ms) in &scopes {
            println!("  {n}: {:.1} us", ms * 1000.0 / f64::from(frames));
        }
        println!(
            "a frame of 200 quiet scripts: {:.1} us",
            t.elapsed().as_secs_f64() * 1e6 / f64::from(frames)
        );
    }

    /// A field named as a function of a script's life (`start`, `update`…) takes its place:
    /// the script is told so, once, and the rest of it runs.
    #[test]
    fn fields_named_as_lifecycle_functions_are_told() {
        let dir = temp("lifecycle");
        let path = write(
            &dir,
            "follower.luau",
            r#"local Follower = GameScript()
Follower.start = 0
function Follower:update()
    Log.info("updated")
end
return Follower
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Follower", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("f"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        rt.update(&mut scene, 0.1, &Input::default());
        let logs = rt.take_logs();
        let warnings: Vec<&LogLine> = logs.iter().filter(|l| l.level == Level::Warning).collect();
        assert_eq!(warnings.len(), 1, "{logs:?}");
        assert!(
            warnings[0].text.contains("start is a number")
                && warnings[0].text.contains("start() won't run"),
            "{}",
            warnings[0].text
        );
        assert_eq!(
            logs.iter().filter(|l| l.text == "updated").count(),
            2,
            "the rest runs"
        );
    }

    #[test]
    fn scripts_change_the_graphics_settings() {
        let dir = temp("graphics");
        let path = write(
            &dir,
            "options.luau",
            r#"--!strict
local Options = GameScript()
function Options:start()
    Log.info(Graphics.shadows, Graphics.render_scale)
    Graphics.render_scale = 0.1
    Graphics.upscaler = "DittoSR"
    Log.info(Graphics.upscaler)
    Graphics.upscaler = "Point"
    Graphics.shadow_filtering = "PCSS"
    Graphics.shadow_cascades = 2
    Graphics.shadow_softness = 9
    Log.info(Graphics.texture_quality)
    Graphics.texture_quality = "Low"
    local refused = pcall(function()
        (Graphics :: any).texture_quality = "Ultra"
    end)
    Log.info(Graphics.texture_quality, refused)
    local ok = pcall(function()
        (Graphics :: any).shadows = "Ultra"
    end)
    Log.info(ok)
    Log.info(Graphics.frame_generation)
    Graphics.frame_generation = "3x"
    local on = pcall(function()
        (Graphics :: any).frame_generation = true
    end)
    Log.info(Graphics.frame_generation, on)
    Log.info(Graphics.hdr_output, Graphics.paper_white, Graphics.hdr_supported)
    Graphics.hdr_output = "Auto"
    Graphics.paper_white = 5
    Graphics.peak_brightness = 1400
    local told = pcall(function()
        (Graphics :: any).hdr_supported = true
    end)
    Log.info(told)
end
return Options
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Options", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("o"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let start = GraphicsSettings {
            shadows: ShadowQuality::High,
            ..Default::default()
        };
        rt.set_graphics(&start);
        assert!(rt.take_graphics().is_none(), "nothing changed yet");
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            [
                "High  1",
                "DittoSR",
                "High",
                "Low  false",
                "false",
                "Off",
                "3x  false",
                "Off  200  false",
                "false"
            ]
        );
        let Some(g) = rt.take_graphics() else {
            unreachable!("the script changed them");
        };
        assert_eq!(g.render_scale, 0.25, "kept within its range");
        assert_eq!(g.upscaler, Upscaler::Point, "every upscaler, Point too");
        assert_eq!(g.frame_generation, FrameGeneration::X3);
        assert_eq!(g.hdr_output, HdrOutput::Auto);
        assert_eq!(g.paper_white, 10.0, "kept within its range");
        assert_eq!(g.peak_brightness, 1400.0);
        assert_eq!(g.texture_quality, TextureQuality::Low);
        assert_eq!(
            g.shadow_filtering,
            umbara_scene::settings::ShadowFiltering::Pcss
        );
        assert_eq!(
            (g.cascades(), g.softness()),
            (2, 4.0),
            "kept within their ranges"
        );
        assert_eq!(
            g.shadows,
            ShadowQuality::High,
            "an unknown choice is refused"
        );
        assert!(rt.take_graphics().is_none());
    }

    /// A volume's effects (`self.post_volume.bloom.intensity`): read as its profile has them,
    /// changed for it alone (on the Volume, for the frame to blend), back to the profile's with
    /// `reset`; unknown effects, settings, choices and values of another kind are refused.
    #[test]
    fn scripts_change_a_volumes_effects() {
        use umbara_scene::components::{PostProfile, PostProfileRef, Volume};
        use umbara_scene::settings::{PostOverride, PostValue};
        struct Source(ScriptCode);
        impl ScriptSource for Source {
            fn script(&self, _: &str) -> Result<ScriptCode, String> {
                Ok(self.0.clone())
            }
            fn post_profiles(&self) -> Vec<(String, PostProfile)> {
                let mut p = PostProfile::default();
                p.bloom.intensity = 0.25;
                p.vignette.enabled = true;
                vec![("p".to_owned(), p)]
            }
        }
        let code = ScriptCode {
            name: "fader".to_owned(),
            code: br#"--!strict
local Fader = GameScript()
local frames = 0
local function show(v: PostVolume): string
    return string.format("%s %.2f %s %s %.2f", tostring(v.bloom.enabled), v.bloom.intensity,
        v.ambient_occlusion.quality, tostring(v.vignette.enabled), v.weight)
end
function Fader:start()
    local v = self.post_volume
    Log.info(show(v))
    v.bloom.enabled = true
    v.bloom.intensity = 0.8
    v.vignette.color = Color(1, 0, 0)
    v.ambient_occlusion.quality = "High"
    v.weight = 0.5
    Log.info(show(v))
    local refused = 0
    for _, f in {
        function() (v :: any).lens_flare.enabled = true end,
        function() (v.bloom :: any).sparkle = 1 end,
        function() (v.ambient_occlusion :: any).quality = "Ultra" end,
        function() (v.bloom :: any).intensity = "high" end,
        function() (v :: any).bloom = {} end,
    } do
        if not pcall(f) then
            refused += 1
        end
    end
    Log.info(tostring(refused))
    v:reset("vignette")
end
function Fader:update(dt: number)
    frames += 1
    if frames == 2 then
        self.post_volume:reset()
        Log.info(show(self.post_volume))
    end
end
return Fader
"#
            .to_vec(),
            file: None,
        };
        let mut scene = Scene::new("t");
        let e = scene.spawn("Volume", None);
        scene.insert(
            e,
            Volume {
                profile: PostProfileRef::new("p"),
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("fader"))],
            },
        );
        let rt = Runtime::new(&scene, &Source(code));
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            [
                "false 0.25 Medium true 1.00",
                "true 0.80 High true 0.50",
                "5"
            ]
        );
        let set = |path: &str, value: PostValue| PostOverride {
            path: path.to_owned(),
            value,
        };
        let overrides = scene
            .get::<Volume>(e)
            .map(|v| v.overrides)
            .unwrap_or_default();
        assert_eq!(
            overrides,
            [
                set("bloom.enabled", PostValue::Bool(true)),
                set("bloom.intensity", PostValue::Number(0.8)),
                set(
                    "ambient_occlusion.quality",
                    PostValue::Choice("High".into())
                ),
            ],
            "the vignette's colour reset"
        );
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            ["false 0.25 Medium true 0.50"],
            "its profile's again"
        );
        assert!(
            scene
                .get::<Volume>(e)
                .is_some_and(|v| v.overrides.is_empty())
        );
    }

    /// What `umbara.d.luau`'s `PostVolume` should have for its effects: each with its settings, as
    /// the engine has them.
    fn volume_effects_declaration() -> String {
        use umbara_scene::volume::SettingKind;
        let mut out = String::new();
        for (effect, settings) in umbara_scene::volume::post_settings() {
            out.push_str(&format!("\t{effect}: {{\n"));
            for (name, kind) in settings {
                let ty = match kind {
                    SettingKind::Number => "number".to_owned(),
                    SettingKind::Boolean => "boolean".to_owned(),
                    SettingKind::Vector => "vector".to_owned(),
                    SettingKind::Choice(names) => names
                        .iter()
                        .map(|n| format!("\"{n}\""))
                        .collect::<Vec<_>>()
                        .join(" | "),
                };
                out.push_str(&format!("\t\t{name}: {ty},\n"));
            }
            out.push_str("\t}\n");
        }
        out
    }

    /// `umbara.d.luau` declares a volume's effects as the engine has them (a new effect or
    /// setting fails this: the message has the lines to paste, comments aside).
    #[test]
    fn volume_effects_are_declared_as_the_engine_has_them() {
        let expected = volume_effects_declaration();
        // As declared, without the comments describing each effect.
        let declared: String = include_str!("umbara.d.luau")
            .lines()
            .filter(|l| !l.trim_start().starts_with("--"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(
            declared.contains(&expected),
            "umbara.d.luau's PostVolume should have:\n{expected}"
        );
    }

    #[test]
    fn scripts_lock_and_hide_the_pointer() {
        let dir = temp("cursor");
        let path = write(
            &dir,
            "aim.luau",
            r#"--!strict
local Aim = GameScript()
function Aim:start()
    Log.info(Screen.cursor_locked, Screen.cursor_visible)
    Screen.cursor_locked = true
    local wrong = pcall(function()
        (Screen :: any).width = 3
    end)
    local not_bool = pcall(function()
        (Screen :: any).cursor_visible = 1
    end)
    Log.info(Screen.cursor_locked, wrong, not_bool)
end
function Aim:update()
    if Input.key_pressed("escape") then
        Screen.cursor_locked = false
        Screen.cursor_visible = false
        Log.info(Screen.width, Screen.height)
    end
end
return Aim
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Aim", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("a"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        assert_eq!(rt.cursor(), Cursor::default());
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["false  true", "true  false  false"]);
        let c = rt.cursor();
        assert!(c.locked && c.visible && !c.shown(), "locked hides it");
        let mut input = Input::default();
        input.pressed.insert("escape".to_owned());
        input.down.insert("escape".to_owned());
        input.screen = [640.0, 360.0];
        rt.update(&mut scene, 0.1, &input);
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            ["640  360"],
            "the size now, not when the script loaded"
        );
        let c = rt.cursor();
        assert!(!c.locked && !c.visible && !c.shown());
    }

    /// A script's HTTP request is answered in a later frame: its callback runs, and a
    /// coroutine waiting for it goes on; a UDP socket gets what it sends itself.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn scripts_make_requests_and_open_sockets() {
        use std::io::Write;
        let Ok(l) = std::net::TcpListener::bind("127.0.0.1:0") else {
            unreachable!("a local port");
        };
        let port = l.local_addr().map_or(0, |a| a.port());
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut s, _)) = l.accept() else {
                    return;
                };
                let _ = crate::net::tests::read_request(&mut s);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 17\r\n\r\n{\"best\": [3, 14]}",
                );
            }
        });
        let dir = temp("net");
        let path = write(
            &dir,
            "online.luau",
            &format!(
                r#"--!strict
local Online = GameScript()
function Online:start()
    local r = Http.get("http://127.0.0.1:{port}/best")
    r.on_done = function(done)
        Log.info("callback", done.ok, done.status, done:json().best[2])
    end
    self:start_coroutine(function()
        local again = Http.post("http://127.0.0.1:{port}/best", {{ name = "Ada" }}):wait()
        Log.info("waited", again.status, again.headers["content-type"] or again.headers["Content-Type"])
    end)
    self.udp = Net.udp(0)
end
function Online:update()
    if self.udp.open and not self.sent then
        self.sent = true
        local port = string.match(self.udp.local_address, ":(%d+)$")
        self.udp:send("echo", "127.0.0.1", tonumber(port))
    end
    local data = self.udp:receive()
    if data then
        Log.info("udp", data)
    end
end
return Online
"#
            ),
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Online", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("o"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let mut texts: Vec<String> = Vec::new();
        let start = std::time::Instant::now();
        while texts.len() < 3 && start.elapsed() < std::time::Duration::from_secs(5) {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
            texts.extend(rt.take_logs().into_iter().map(|l| l.text));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        texts.sort();
        assert_eq!(
            texts,
            [
                "callback  true  200  14",
                "udp  echo",
                "waited  200  application/json"
            ]
        );
    }

    /// A script makes a mesh and a texture, gives them to its renderer, changes them; what
    /// it made goes with the runtime.
    #[test]
    fn scripts_make_meshes_and_textures() {
        use umbara_scene::components::MeshRenderer;
        let dir = temp("procedural");
        let path = write(
            &dir,
            "maker.luau",
            r#"--!strict
local Maker = GameScript()
function Maker:start()
    local m = Mesh.create({
        vertices = { vector.create(0, 0, 0), vector.create(1, 0, 0), vector.create(0, 0, -1) },
        triangles = { 1, 2, 3 },
        colors = { Color(1, 0, 0), Color(0, 1, 0), Color(0, 0, 1) },
    })
    self.renderer.mesh = m
    local back = m:get()
    Log.info(#back.vertices, #back.triangles, back.normals[1].y)
    local t = Texture.create(2, 2, { filter = "point" })
    t:fill(Color(0, 0, 1))
    t:set_pixel(1, 0, Color(1, 0, 0), 0.5)
    local c, a = t:get_pixel(1, 0)
    Log.info(c.x, a)
    t:apply()
    self.renderer:set_texture("base_map", t)
    Log.info(pcall(function() Mesh.create({ vertices = { vector.zero }, triangles = { 1, 2, 3 } }) end))
    self.mesh = m
end
function Maker:update()
    self.mesh:set({
        vertices = { vector.create(0, 0, 0), vector.create(2, 0, 0), vector.create(0, 0, -2) },
        triangles = { 1, 2, 3 },
    })
end
return Maker
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Maker", None);
        scene.insert(e, MeshRenderer::default());
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("m"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts.len(), 3, "{texts:?}");
        assert_eq!(texts[0], "3  3  1");
        assert_eq!(texts[1], "1  0.501960813999176");
        assert!(
            texts[2].starts_with("false") && texts[2].contains("isn't one of the 1 vertices"),
            "{}",
            texts[2]
        );
        let mesh = scene
            .get::<MeshRenderer>(e)
            .map(|r| r.mesh.0)
            .unwrap_or_default();
        assert!(umbara_assets::generated::is_generated(&mesh), "{mesh}");
        let Some(m) = umbara_assets::generated::mesh(&mesh) else {
            unreachable!("made");
        };
        assert!((m.max.x - 2.0).abs() < 1e-5, "changed in update");
        let texture = scene
            .get::<umbara_scene::MaterialOverrides>(e)
            .and_then(|o| match o.0.get("base_map") {
                Some(umbara_scene::ShaderValue::Texture(t)) => Some(t.clone()),
                _ => None,
            });
        let Some((img, import)) = texture.and_then(|t| umbara_assets::generated::image(&t)) else {
            unreachable!("the texture is the renderer's");
        };
        assert_eq!(&img.rgba[4..8], &[255, 0, 0, 128]);
        assert_eq!(&img.rgba[0..4], &[0, 0, 255, 255]);
        assert_eq!(import.filter, umbara_assets::material::TextureFilter::Point);
        drop(rt);
        assert!(
            umbara_assets::generated::mesh(&mesh).is_none(),
            "gone with the runtime"
        );
    }

    /// A script follows a spline: its length, a place along it (in the world, the entity
    /// moved), and how far along the place nearest a point is.
    #[test]
    fn scripts_follow_splines() {
        use umbara_scene::spline::{Spline, SplinePoint};
        let dir = temp("spline");
        let path = write(
            &dir,
            "rider.luau",
            r#"--!strict
local Rider = GameScript()
function Rider:start()
    local s = self.spline
    local p = s:at(5)
    Log.info(s.length, p.position.x, p.position.z, p.forward.z, p.distance)
    local d, at = s:nearest(vector.create(10, 3, -12))
    Log.info(d, at.x, at.z, s.closed)
end
return Rider
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Track", None);
        scene.set_transform(
            e,
            umbara_scene::components::Transform::from_position(glam::Vec3::new(10.0, 0.0, 0.0)),
        );
        scene.insert(
            e,
            Spline {
                points: [0.0, -10.0, -20.0]
                    .iter()
                    .map(|&z| SplinePoint {
                        position: glam::Vec3::new(0.0, 0.0, z),
                        ..SplinePoint::default()
                    })
                    .collect(),
                ..Spline::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("r"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["20  10  -5  -1  5", "12  10  -12  false"]);
    }

    /// What scripts save outlives their runtime: the next scene's, and the next session's.
    #[test]
    fn scripts_save_between_sessions() {
        let dir = temp("save");
        let saves = dir.join("Saves");
        let path = write(
            &dir,
            "progress.luau",
            r#"--!strict
local Progress = GameScript()
function Progress:start()
    local runs = Save.get("runs", 0) + 1
    Save.set("runs", runs)
    Save.set("hero", { name = "Ada", items = { "sword", "shield" }, at = vector.create(1, 2, 3) })
    local hero = Save.get("hero")
    Log.info(runs, hero.name, hero.items[2], hero.at.y, Save.slot, Save.has("nope"))
    Log.info(pcall(function() Save.set("bad", function() end) end))
    Log.info(pcall(function() Save.set("e", self.entity) end))
    Save.set("gone", true)
    Save.set("gone", nil)
    Log.info(table.concat(Save.keys(), ","))
end
return Progress
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Progress", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("p"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let run = |scene: &mut Scene, saves: save::Saves| {
            let rt = Runtime::new(scene, &source);
            let Ok(mut rt) = rt else {
                unreachable!("{:?}", rt.err());
            };
            rt.set_saves(saves);
            rt.update(scene, 0.1, &Input::default());
            let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
            (rt, texts)
        };
        // A session: the first run, then the next scene's runtime, given the same saves.
        let (mut rt, texts) = run(&mut scene, save::Saves::at(&saves));
        assert_eq!(texts[0], "1  Ada  shield  2  save  false");
        assert!(texts[1].starts_with("false"), "{}", texts[1]);
        assert!(
            texts[2].starts_with("false"),
            "entities aren't saved: {}",
            texts[2]
        );
        assert_eq!(texts[3], "hero,runs");
        let (rt2, texts) = run(&mut scene, rt.take_saves());
        assert_eq!(texts[0], "2  Ada  shield  2  save  false");
        drop(rt);
        assert!(!saves.join("save.usave").exists(), "not written yet");
        drop(rt2);
        // The game stopped: written; the next session reads it.
        assert!(saves.join("save.usave").exists());
        let (_rt, texts) = run(&mut scene, save::Saves::at(&saves));
        assert_eq!(texts[0], "3  Ada  shield  2  save  false");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scripts_move_synths_and_fire_their_events() {
        use umbara_scene::audio::AudioCommand;
        let dir = temp("synth");
        let path = write(
            &dir,
            "engine.luau",
            r#"--!strict
local Engine = GameScript()
Engine.laser = AudioClip()
function Engine:update()
    self.audio:set("rpm", 3000)
    self.audio:set("throttle", 0.5)
    self.audio:trigger("backfire")
    self.audio:play_one_shot("pop", 1, 1, { size = 2 })
    Audio.play_clip_at("laser", vector.create(0, 1, 0), 0.5, 1.2, { pitch = 2, bright = 1 })
    Log.info(pcall(function() self.audio:set("rpm", "fast" :: any) end))
end
return Engine
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Car", None);
        scene.insert(e, umbara_scene::components::AudioSource::default());
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("e"))],
            },
        );
        let id = scene.id(e);
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            rt.take_audio_commands(),
            vec![
                AudioCommand::SetParam {
                    id,
                    name: "rpm".into(),
                    value: 3000.0
                },
                AudioCommand::SetParam {
                    id,
                    name: "throttle".into(),
                    value: 0.5
                },
                AudioCommand::Trigger {
                    id,
                    name: "backfire".into()
                },
                AudioCommand::OneShot {
                    clip: "pop".into(),
                    from: Some(id),
                    at: None,
                    volume: 1.0,
                    pitch: 1.0,
                    params: vec![("size".into(), 2.0)],
                },
                AudioCommand::OneShot {
                    clip: "laser".into(),
                    from: None,
                    at: Some(Vec3::Y),
                    volume: 0.5,
                    pitch: 1.2,
                    params: vec![("bright".into(), 1.0), ("pitch".into(), 2.0)],
                },
            ]
        );
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert!(
            texts.len() == 1
                && texts[0].starts_with("false")
                && texts[0].contains("takes a number"),
            "{texts:?}"
        );
    }

    #[test]
    fn scripts_play_sounds_through_the_host() {
        use umbara_scene::audio::AudioCommand;
        let dir = temp("audio");
        let path = write(
            &dir,
            "jukebox.luau",
            r#"--!strict
local Jukebox = GameScript()
Jukebox.jingle = AudioClip()
function Jukebox:start()
    self.audio.volume = 0.5
    self.audio:play()
    Log.info(self.audio.is_playing, self.audio.volume, self.audio.clip)
    self.audio:play_one_shot("coin", 0.8, 1.5)
    Audio.play_clip_at("boom", vector.create(1, 2, 3))
    Audio.volume = 0.25
    Audio.set_bus_filter("music", "lowpass", 600, 0.5)
    Audio.set_bus_reverb("effects", 0.3)
    Audio.clear_bus_filter("music")
    Log.info(pcall(function() Audio.set_bus_filter("music", "bandstop") end))
end
function Jukebox:update()
    Log.info(self.audio.is_playing, self.audio.time, self.audio.length)
    self.audio.time = 2
end
return Jukebox
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Jukebox", None);
        scene.insert(
            e,
            umbara_scene::components::AudioSource {
                clip: umbara_scene::components::AudioClipRef::new("song"),
                play_on_start: false,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("j"))],
            },
        );
        let id = scene.id(e);
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            rt.take_audio_commands(),
            vec![
                AudioCommand::Play(id),
                AudioCommand::OneShot {
                    clip: "coin".into(),
                    from: Some(id),
                    at: None,
                    volume: 0.8,
                    pitch: 1.5,
                    params: Vec::new(),
                },
                AudioCommand::OneShot {
                    clip: "boom".into(),
                    from: None,
                    at: Some(Vec3::new(1.0, 2.0, 3.0)),
                    volume: 1.0,
                    pitch: 1.0,
                    params: Vec::new(),
                },
                AudioCommand::BusFilter {
                    bus: umbara_scene::components::AudioBus::Music,
                    filter: umbara_scene::audio::BusFilter::LowPass,
                    cutoff: 600.0,
                    resonance: 0.0,
                    seconds: 0.5
                },
                AudioCommand::BusReverb {
                    bus: umbara_scene::components::AudioBus::Effects,
                    mix: 0.3,
                    room: 0.6,
                    damping: 0.5,
                    seconds: 0.0
                },
                AudioCommand::BusFilter {
                    bus: umbara_scene::components::AudioBus::Music,
                    filter: umbara_scene::audio::BusFilter::Off,
                    cutoff: 1500.0,
                    resonance: 0.0,
                    seconds: 0.0
                },
                AudioCommand::Seek(id, 2.0),
            ]
        );
        // The engine says where the source is: scripts read it, and move it.
        rt.set_audio_times(HashMap::from([(id, (1.25, 3.5))]));
        rt.update(&mut scene, 0.1, &Input::default());
        assert!(
            rt.take_audio_commands()
                .contains(&AudioCommand::Seek(id, 2.0))
        );
        assert_eq!(rt.audio_volume(), 0.25);
        let Some(src) = scene.get::<umbara_scene::components::AudioSource>(e) else {
            unreachable!()
        };
        assert_eq!(src.volume, 0.5, "the component's fields");
        // The host says it ended: scripts see it.
        rt.set_audio_playing(std::collections::HashSet::new());
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts.len(), 5, "{texts:?}");
        assert_eq!(texts[0], "true  0.5  song");
        assert!(texts[1].starts_with("false") && texts[1].contains("no such filter"));
        // Its time: none yet, then the engine's, then where it was moved to.
        assert_eq!(
            texts[2..],
            ["true  0  0", "true  1.25  3.5", "false  2  3.5"]
        );
    }

    #[test]
    fn scripts_read_json_csv_and_text_files() {
        let dir = temp("data");
        let path = write(
            &dir,
            "reader.luau",
            r#"--!strict
local Reader = GameScript()
Reader.enemies = DataFile()
function Reader:start()
    local level = Data.json("Levels/one.json")
    Log.info(level.name, level.size[2], #level.spawns, level.spawns[1].kind)
    local rows = Data.csv(self.enemies, true)
    Log.info(#rows, rows[2].name, rows[2].hp + 1, rows[1].line)
    Log.info(Data.text("Assets/notes.txt"), Data.text("nope.txt") == nil)
    local back = Data.parse_json(Data.to_json({ a = 1, list = { 1, 2 } }))
    Log.info(back.a, back.list[2], Data.to_json({}))
    local ok, err = pcall(Data.json, "missing.json")
    Log.info(ok, string.find(tostring(err), "no data file") ~= nil)
end
return Reader
"#,
        );
        struct Source {
            path: std::path::PathBuf,
            dir: std::path::PathBuf,
        }
        impl ScriptSource for Source {
            fn script(&self, _: &str) -> Result<ScriptCode, String> {
                ScriptCode::read(&self.path, &self.dir)
            }
            fn data_files(&self) -> Vec<data::DataFile> {
                let f = |guid: &str, path: &str, text: &str| data::DataFile {
                    guid: guid.into(),
                    path: path.into(),
                    text: text.into(),
                };
                vec![
                    f(
                        "lvl",
                        "Levels/one.json",
                        r#"{"name": "Caves", "size": [10, 20], "spawns": [{"kind": "bat"}]}"#,
                    ),
                    f(
                        "enm",
                        "enemies.csv",
                        "name,hp,line\nBat,3,\"Eek, eek\"\nOgre,12,Grr\n",
                    ),
                    f("txt", "notes.txt", "hello"),
                ]
            }
        }
        let mut scene = Scene::new("t");
        let e = scene.spawn("Reader", None);
        let mut slot = ScriptSlot::new(ScriptRef::new("r"));
        slot.set_field("enemies", ScriptValue::Asset("enm".into()));
        scene.insert(e, Scripts { slots: vec![slot] });
        let source = Source {
            path: path.clone(),
            dir: dir.clone(),
        };
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            [
                "Caves  20  1  bat",
                "2  Ogre  13  Eek, eek",
                "hello  true",
                "1  2  []",
                "false  true"
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A script's own names win over the components an instance is given: a field called
    /// `spline` is the data file set in it, a value called `line` is the script's, while
    /// `self.wheel` and `self.transform` are still the entity's.
    #[test]
    fn declared_names_win_over_component_handles() {
        let dir = temp("own-names");
        let path = write(
            &dir,
            "timer.luau",
            r#"local Timer = GameScript()
Timer.spline = DataFile()
Timer.line = 3
function Timer:start()
    Log.info(Data.text(self.spline), self.line, self.wheel ~= nil, self.transform ~= nil)
end
return Timer
"#,
        );
        struct Source {
            path: std::path::PathBuf,
            dir: std::path::PathBuf,
        }
        impl ScriptSource for Source {
            fn script(&self, _: &str) -> Result<ScriptCode, String> {
                ScriptCode::read(&self.path, &self.dir)
            }
            fn data_files(&self) -> Vec<data::DataFile> {
                vec![data::DataFile {
                    guid: "pts".into(),
                    path: "Data/points.json".into(),
                    text: "points".into(),
                }]
            }
        }
        let mut scene = Scene::new("t");
        let e = scene.spawn("Timer", None);
        let mut slot = ScriptSlot::new(ScriptRef::new("t"));
        slot.set_field("spline", ScriptValue::Asset("pts".into()));
        scene.insert(e, Scripts { slots: vec![slot] });
        let source = Source {
            path: path.clone(),
            dir: dir.clone(),
        };
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["points  3  true  true"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A clip the host can't load is said once, and not asked for again every frame.
    #[test]
    fn missing_clips_are_reported_once() {
        use umbara_scene::components::{Animation, AnimationClipRef};
        let mut scene = Scene::new("t");
        let e = scene.spawn("Bob", None);
        scene.insert(
            e,
            Animation {
                clip: AnimationClipRef::new("broken"),
                ..Default::default()
            },
        );
        let source = |g: &str| -> Result<ScriptCode, String> { Err(g.to_owned()) };
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(rt.wanted_animation_clips(), ["broken"]);
        rt.missing_animation("broken", "animation clip");
        for _ in 0..3 {
            rt.update(&mut scene, 0.1, &Input::default());
            assert!(
                rt.wanted_animation_clips().is_empty(),
                "not asked for again"
            );
        }
        rt.missing_animation("broken", "animation clip");
        let warned = rt
            .take_logs()
            .into_iter()
            .filter(|l| l.text.contains("broken"))
            .count();
        assert_eq!(warned, 1, "said once");
    }

    #[test]
    fn animations_play_and_scripts_control_them() {
        use umbara_scene::animation::{
            AnimationClip, AnimationTrack, Interpolation, KeyValue, Keyframe,
        };
        use umbara_scene::components::{Animation, AnimationClipRef};
        let dir = temp("anim");
        let path = write(
            &dir,
            "director.luau",
            r#"--!strict
local Director = GameScript()
function Director:update()
    if Time.frame == 3 then
        Log.info(self.animation.length, self.animation.is_playing)
        self.animation:pause()
        self.animation.time = 0.5
    end
end
return Director
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Lift", None);
        scene.insert(
            e,
            Animation {
                clip: AnimationClipRef::new("lift"),
                looping: false,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("d"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let y = |s: &Scene| s.transform(e).position.y;
        rt.update(&mut scene, 0.25, &Input::default());
        assert_eq!(rt.wanted_animation_clips(), ["lift".to_owned()]);
        // Up 4 meters in 2 seconds.
        let key = |time: f32, y: f32| Keyframe {
            time,
            value: KeyValue::Vector(Vec3::new(0.0, y, 0.0)),
            interpolation: Interpolation::Linear,
        };
        rt.provide_animation_clip(
            "lift",
            AnimationClip {
                rest: Vec::new(),
                events: Vec::new(),
                tracks: vec![AnimationTrack {
                    path: String::new(),
                    property: "Transform.position".into(),
                    keys: vec![key(0.0, 0.0), key(2.0, 4.0)],
                }],
            },
        );
        rt.update(&mut scene, 0.25, &Input::default());
        assert!((y(&scene) - 0.5).abs() < 1e-4, "{}", y(&scene));
        // Frame 3: the script pauses it and puts it at half a second.
        rt.update(&mut scene, 0.25, &Input::default());
        rt.update(&mut scene, 0.25, &Input::default());
        assert!((y(&scene) - 1.0).abs() < 1e-4, "{}", y(&scene));
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["2  true"]);
        rt.update(&mut scene, 0.25, &Input::default());
        assert!((y(&scene) - 1.0).abs() < 1e-4, "paused");
    }

    /// A script holding a paused clip at one time every frame (a timeline before its clip
    /// starts) poses it once: the pose isn't put on again until the time moves.
    #[test]
    fn a_clip_held_at_one_time_is_posed_once() {
        use umbara_scene::animation::{
            AnimationClip, AnimationTrack, Interpolation, KeyValue, Keyframe,
        };
        use umbara_scene::components::{Animation, AnimationClipRef};
        let dir = temp("anim-hold");
        let path = write(
            &dir,
            "holder.luau",
            r#"--!strict
local Holder = GameScript()
function Holder:start()
    self.animation:play()
    self.animation:pause()
end
function Holder:update()
    self.animation.time = if Time.frame < 6 then 0.5 else 1.0
end
return Holder
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Lift", None);
        scene.insert(
            e,
            Animation {
                clip: AnimationClipRef::new("lift"),
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("h"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let y = |s: &Scene| s.transform(e).position.y;
        let key = |time: f32, y: f32| Keyframe {
            time,
            value: KeyValue::Vector(Vec3::new(0.0, y, 0.0)),
            interpolation: Interpolation::Linear,
        };
        rt.update(&mut scene, 0.1, &Input::default());
        rt.provide_animation_clip(
            "lift",
            AnimationClip {
                rest: Vec::new(),
                events: Vec::new(),
                tracks: vec![AnimationTrack {
                    path: String::new(),
                    property: "Transform.position".into(),
                    keys: vec![key(0.0, 0.0), key(2.0, 4.0)],
                }],
            },
        );
        rt.update(&mut scene, 0.1, &Input::default());
        assert!(
            (y(&scene) - 1.0).abs() < 1e-4,
            "posed at 0.5 s: {}",
            y(&scene)
        );
        // Moved by hand: the clip held where it was leaves it there.
        scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 7.0, 0.0)));
        for _ in 0..3 {
            rt.update(&mut scene, 0.1, &Input::default());
            assert!(
                (y(&scene) - 7.0).abs() < 1e-4,
                "not posed again: {}",
                y(&scene)
            );
        }
        // Frame 6: held at 1 s, posed there.
        rt.update(&mut scene, 0.1, &Input::default());
        assert!(
            (y(&scene) - 2.0).abs() < 1e-4,
            "posed at 1 s: {}",
            y(&scene)
        );
    }

    /// A clip walking its hips forward moves the character instead (root motion), its hips
    /// kept over it; a head looks at its target after the animations.
    #[test]
    fn root_motion_walks_the_entity_and_heads_look_after_animating() {
        use umbara_scene::animation::{
            AnimationClip, AnimationTrack, Interpolation, KeyValue, Keyframe,
        };
        use umbara_scene::components::{Animation, AnimationClipRef};
        use umbara_scene::rig::LookAt;
        let mut scene = Scene::new("t");
        let walker = scene.spawn("Walker", None);
        let hips = scene.spawn("Hips", Some(walker));
        let head = scene.spawn("Head", Some(hips));
        let target = scene.spawn("Target", None);
        scene.set_transform(target, Transform::from_position(Vec3::new(-5.0, 1.0, 0.0)));
        let tid = scene.id(target);
        scene.insert(
            walker,
            Animation {
                clip: AnimationClipRef::new("walk"),
                apply_root_motion: true,
                ..Default::default()
            },
        );
        scene.insert(
            walker,
            LookAt {
                bone: "Hips/Head".into(),
                target: tid,
                max_angle: 180.0,
                ..Default::default()
            },
        );
        let source = |_: &str| Err::<ScriptCode, String>("none".into());
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        // Two meters forward in two seconds, at hip height.
        let key = |time: f32, z: f32| Keyframe {
            time,
            value: KeyValue::Vector(Vec3::new(0.0, 1.0, z)),
            interpolation: Interpolation::Linear,
        };
        rt.provide_animation_clip(
            "walk",
            AnimationClip {
                rest: Vec::new(),
                events: Vec::new(),
                tracks: vec![AnimationTrack {
                    path: "Hips".into(),
                    property: "Transform.position".into(),
                    keys: vec![key(0.0, 0.0), key(2.0, 2.0)],
                }],
            },
        );
        for _ in 0..4 {
            rt.update(&mut scene, 0.25, &Input::default());
        }
        let z = scene.transform(walker).position.z;
        assert!((z - 1.0).abs() < 1e-3, "walked by the clip: {z}");
        assert!(
            scene.transform(hips).position.z.abs() < 1e-4,
            "the hips kept over it"
        );
        let front = scene.global_matrix(head).to_scale_rotation_translation().1 * Vec3::Z;
        assert!(front.x < -0.9, "looking at the target: {front}");
    }

    /// A clip made for another skeleton (its hips "mixamorig:Hips" under "Armature") plays on
    /// this one's "Hips" when retargeted, its walk moving the entity.
    #[test]
    fn retargeted_clips_play_on_other_skeletons_with_root_motion() {
        use umbara_scene::animation::{
            AnimationClip, AnimationTrack, Interpolation, KeyValue, Keyframe, RestPose,
        };
        use umbara_scene::components::{Animation, AnimationClipRef};
        let mut scene = Scene::new("t");
        let walker = scene.spawn("Walker", None);
        let hips = scene.spawn("Hips", Some(walker));
        scene.set_transform(hips, Transform::from_position(Vec3::new(0.0, 1.0, 0.0)));
        scene.insert(
            walker,
            Animation {
                clip: AnimationClipRef::new("walk"),
                apply_root_motion: true,
                retarget: true,
                ..Default::default()
            },
        );
        let source = |_: &str| Err::<ScriptCode, String>("none".into());
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let key = |time: f32, z: f32| Keyframe {
            time,
            value: KeyValue::Vector(Vec3::new(0.0, 1.0, z)),
            interpolation: Interpolation::Linear,
        };
        let path = "Armature/mixamorig:Hips".to_owned();
        rt.provide_animation_clip(
            "walk",
            AnimationClip {
                rest: vec![RestPose {
                    path: path.clone(),
                    position: Vec3::Y,
                    rotation: Quat::IDENTITY,
                }],
                events: Vec::new(),
                tracks: vec![AnimationTrack {
                    path,
                    property: "Transform.position".into(),
                    keys: vec![key(0.0, 0.0), key(2.0, 2.0)],
                }],
            },
        );
        for _ in 0..5 {
            rt.update(&mut scene, 0.25, &Input::default());
        }
        let z = scene.transform(walker).position.z;
        assert!(z > 0.5 && z < 1.3, "walked by the retargeted clip: {z}");
        let h = scene.transform(hips).position;
        assert!(
            h.z.abs() < 0.3 && (h.y - 1.0).abs() < 1e-4,
            "the hips kept over it: {h}"
        );
    }

    /// Scripts hear the events their entity's clip plays past, and crossfade it into
    /// another clip.
    #[test]
    fn scripts_hear_clip_events_and_crossfade() {
        use umbara_scene::animation::{
            AnimationClip, AnimationEvent, AnimationTrack, Interpolation, KeyValue, Keyframe,
        };
        use umbara_scene::components::{Animation, AnimationClipRef};
        let dir = temp("anim-events");
        let path = write(
            &dir,
            "p.luau",
            r#"local P = GameScript()
P.other = AnimationClip()
function P:on_animation_event(name, value)
    Log.info("event", name, value)
end
function P:update()
    if Time.frame == 4 then
        self.animation:crossfade(self.other, 1)
    end
end
return P
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("E", None);
        scene.insert(
            e,
            Animation {
                clip: AnimationClipRef::new("a"),
                ..Default::default()
            },
        );
        let mut slot = ScriptSlot::new(ScriptRef::new("p"));
        slot.set_field("other", ScriptValue::Asset("b".into()));
        scene.insert(e, Scripts { slots: vec![slot] });
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let held = |y: f32| {
            let key = |time| Keyframe {
                time,
                value: KeyValue::Vector(Vec3::new(0.0, y, 0.0)),
                interpolation: Interpolation::Linear,
            };
            AnimationClip {
                rest: Vec::new(),
                tracks: vec![AnimationTrack {
                    path: String::new(),
                    property: "Transform.position".into(),
                    keys: vec![key(0.0), key(1.0)],
                }],
                events: Vec::new(),
            }
        };
        let mut a = held(0.0);
        a.events.push(AnimationEvent {
            time: 0.5,
            name: "step".into(),
            value: "left".into(),
        });
        rt.provide_animation_clip("a", a);
        rt.provide_animation_clip("b", held(10.0));
        let y = |s: &Scene| s.transform(e).position.y;
        for _ in 0..3 {
            rt.update(&mut scene, 0.25, &Input::default());
        }
        assert_eq!(texts(&mut rt), ["event  step  left"]);
        // Into the other clip over a second: a quarter of the way after a quarter.
        rt.update(&mut scene, 0.25, &Input::default());
        assert!((y(&scene) - 2.5).abs() < 1e-3, "{}", y(&scene));
        rt.update(&mut scene, 0.25, &Input::default());
        assert!((y(&scene) - 5.0).abs() < 1e-3, "{}", y(&scene));
        for _ in 0..3 {
            rt.update(&mut scene, 0.25, &Input::default());
        }
        assert!((y(&scene) - 10.0).abs() < 1e-3, "{}", y(&scene));
        assert!(
            texts(&mut rt).is_empty(),
            "the old clip's events are behind it"
        );
    }

    /// Scripts hear their animator's states start and end, crossfade it and read its
    /// state and layers.
    #[test]
    fn scripts_follow_their_animators_states() {
        use umbara_scene::animator::{AnimatorController, State};
        use umbara_scene::components::{Animator, AnimatorRef};
        let dir = temp("animator-states");
        let path = write(
            &dir,
            "r.luau",
            r#"local R = GameScript()
function R:on_state_enter(state, layer)
    Log.info("enter", state, layer)
end
function R:on_state_exit(state, layer)
    Log.info("exit", state, layer)
end
function R:update()
    if Time.frame == 2 then
        self.animator:crossfade("Run", 0.2)
    elseif Time.frame == 3 then
        Log.info(self.animator:current_state(), self.animator:get_layer_weight(0))
    end
end
return R
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Runner", None);
        scene.insert(
            e,
            Animator {
                controller: AnimatorRef::new("ctl"),
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("r"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let state = |name: &str| State {
            name: name.into(),
            ..Default::default()
        };
        rt.provide_animator(
            "ctl",
            AnimatorController {
                states: vec![state("Idle"), state("Run")],
                default_state: "Idle".into(),
                ..Default::default()
            },
        );
        for _ in 0..3 {
            rt.update(&mut scene, 0.1, &Input::default());
        }
        assert_eq!(
            texts(&mut rt),
            ["enter  Idle  0", "exit  Idle  0", "enter  Run  0", "Run  1"]
        );
    }

    /// Where an animator is in its state (for combo windows and timing), and animators and
    /// waits that go on in real time while the game is paused.
    #[test]
    fn scripts_read_animator_states_and_wait_in_real_time() {
        use umbara_scene::animation::{
            AnimationClip, AnimationTrack, Interpolation, KeyValue, Keyframe,
        };
        use umbara_scene::animator::{AnimatorController, State};
        use umbara_scene::components::{Animator, AnimatorRef};
        let dir = temp("animator-info");
        let path = write(
            &dir,
            "r.luau",
            r#"--!strict
local R = GameScript()
local function show(i: AnimatorStateInfo?)
    if i then
        Log.info(i.name, math.round(i.normalized_time * 100) / 100, i.length, i.looping, i.in_transition, i.previous)
    end
end
function R:start()
    self:start_coroutine(function()
        Time.time_scale = 0
        wait_realtime(0.25)
        Log.info("woke", math.round(Time.time * 10) / 10)
        Time.time_scale = 1
    end)
end
function R:update()
    local a = self.animator
    if Time.frame == 3 then
        show(a:state_info())
        a:crossfade("Run", 0.4)
    elseif Time.frame == 4 then
        show(a:state_info(0))
        Log.info(a:is_in_state("Run"), a:is_in_transition(), a:is_in_state("Idle"))
    end
end
return R
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Runner", None);
        scene.insert(
            e,
            Animator {
                controller: AnimatorRef::new("ctl"),
                unscaled_time: true,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("r"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let key = |time: f32| Keyframe {
            time,
            value: KeyValue::Vector(Vec3::new(time, 0.0, 0.0)),
            interpolation: Interpolation::Linear,
        };
        let clip = AnimationClip {
            tracks: vec![AnimationTrack {
                path: String::new(),
                property: "Transform.position".into(),
                keys: vec![key(0.0), key(1.0)],
            }],
            ..Default::default()
        };
        rt.provide_animation_clip("walk", clip);
        let state = |name: &str| State {
            name: name.into(),
            clip: "walk".into(),
            ..Default::default()
        };
        rt.provide_animator(
            "ctl",
            AnimatorController {
                states: vec![state("Idle"), state("Run")],
                default_state: "Idle".into(),
                ..Default::default()
            },
        );
        for _ in 0..4 {
            rt.update(&mut scene, 0.1, &Input::default());
        }
        let logs = texts(&mut rt);
        // Paused from the first frame, the unscaled animator still moved: 0.2 s into Idle by
        // the third frame (the first ran the state's entry).
        assert_eq!(
            logs,
            [
                "Idle  0.2  1  true  false  nil",
                "Run  0.1  1  true  true  Idle",
                "true  true  false",
                // 0.25 real seconds after the first frame, though the game's time stood
                // still at that frame's.
                "woke  0.1",
            ],
            "{logs:?}"
        );
        // What the editor's Animator tab shows: Run, faded into from Idle, two tenths of
        // the way through (the frame's animation ran after its script asked).
        let live = rt.animator_live(scene.id(e));
        assert_eq!(live.as_ref().map(|l| l.controller.as_str()), Some("ctl"));
        let base = live.and_then(|l| l.layers.into_iter().next());
        assert_eq!(
            base.as_ref().map(|l| (l.state.as_str(), l.from.as_deref())),
            Some(("Run", Some("Idle")))
        );
        let progress = base.map_or(-1.0, |l| l.progress);
        assert!((progress - 0.2).abs() < 0.01, "{progress}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scripts_drive_animators_through_parameters() {
        use umbara_scene::animator::{
            AnimatorController, Condition, ConditionOp, Parameter, ParameterKind, State, Transition,
        };
        use umbara_scene::components::{Animator, AnimatorRef};
        let dir = temp("animator");
        let path = write(
            &dir,
            "runner.luau",
            r#"--!strict
local Runner = GameScript()
function Runner:update()
    Log.info(self.animator.state)
    if Time.frame == 2 then
        self.animator:set_float("speed", 3)
    end
end
return Runner
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Runner", None);
        scene.insert(
            e,
            Animator {
                controller: AnimatorRef::new("ctl"),
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("r"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(rt.wanted_animators(), ["ctl".to_owned()]);
        let state = |name: &str| State {
            name: name.into(),
            ..Default::default()
        };
        rt.provide_animator(
            "ctl",
            AnimatorController {
                layers: Vec::new(),
                parameters: vec![Parameter {
                    name: "speed".into(),
                    kind: ParameterKind::Float,
                    default: 0.0,
                }],
                states: vec![state("Idle"), state("Run")],
                default_state: "Idle".into(),
                transitions: vec![Transition {
                    from: "Idle".into(),
                    to: "Run".into(),
                    conditions: vec![Condition {
                        parameter: "speed".into(),
                        op: ConditionOp::Greater,
                        value: 1.0,
                    }],
                    duration: 0.0,
                    exit_time: None,
                    interruptible: true,
                }],
                ..Default::default()
            },
        );
        for _ in 0..3 {
            rt.update(&mut scene, 0.1, &Input::default());
        }
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        // Set in frame 2's update, the animator moves the same frame (after update).
        assert_eq!(texts, ["nil", "Idle", "Run", "Run"]);
        // How it runs, as `run --dump` shows it.
        let id = scene.id(e);
        assert_eq!(
            rt.animator_state(id).as_deref(),
            Some("Run 0.20s; speed=3.00")
        );
        assert!(rt.animator_state(EntityId(id.0 + 1)).is_none());
    }

    #[test]
    fn time_is_read_as_it_runs() {
        let dir = temp("time");
        let path = write(
            &dir,
            "clock.luau",
            "local Clock = GameScript()
function Clock:update()
    Log.info(Time.frame)
end
return Clock
",
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Clock", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("c"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..3 {
            rt.update(&mut scene, 0.1, &Input::default());
        }
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts.len(), 3);
        assert!(texts[0] != texts[2], "not frozen at load: {texts:?}");
    }

    /// A body made this frame takes a velocity at once.
    #[test]
    fn new_bodies_take_velocities_at_once() {
        let dir = temp("launch");
        let path = write(
            &dir,
            "launcher.luau",
            r#"--!strict
local Launcher = GameScript()
function Launcher:start()
    local ball = Scene.spawn("Ball", "sphere")
    ball:add_component("RigidBody")
    ball:add_component("Collider")
    ball.rigidbody.velocity = vector.create(10, 0, 0)
end
return Launcher
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Launcher", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("l"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..30 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        }
        assert!(rt.take_logs().is_empty());
        let Some(ball) = scene.find("Ball") else {
            unreachable!("spawned");
        };
        let p = transform_of(&scene, ball).position;
        assert!(p.x > 3.0 && p.y < -0.5, "thrown along +X, falling: {p}");
    }

    /// NaN and infinities from scripts reach nothing: a velocity from a zero vector normalized
    /// by hand, gravity, a component's field (a camera's viewport panicked the next frame),
    /// audio. Each is said once, and the value is left as it was.
    #[test]
    fn values_that_arent_finite_are_left_out() {
        let dir = temp("notfinite");
        let path = write(
            &dir,
            "chaser.luau",
            r#"--!strict
local Chaser = GameScript()
function Chaser:start()
    local ball = Scene.spawn("Ball", "sphere")
    ball:add_component("RigidBody")
    ball:add_component("Collider")
    ball.rigidbody.velocity = vector.create(10, 0, 0)
    local dir = vector.create(0, 0, 0)
    ball.rigidbody.velocity = dir / vector.magnitude(dir) * 5
    ball.rigidbody:add_force(vector.create(0/0, 0, 0))
    Physics.gravity = vector.create(0, math.huge, 0)
    local cam = Scene.spawn("Cam")
    cam:add_component("Camera")
    cam:get_component("Camera").viewport_x = 0/0
    Audio.volume = 0/0
end
function Chaser:update(dt)
    self.frames = (self.frames or 0) + 1
    if self.frames == 2 then
        local ball = Scene.find("Ball")
        print(ball.rigidbody.velocity.x, Physics.gravity.y, Audio.volume)
    end
end
return Chaser
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Chaser", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("c"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..3 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        }
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        let said = |what: &str| {
            texts
                .iter()
                .any(|t| t.starts_with(what) && t.contains("finite"))
        };
        for what in [
            "rigidbody.velocity",
            "rigidbody:add_force",
            "Physics.gravity",
            "Camera.viewport_x",
            "Audio.volume",
        ] {
            assert!(said(what), "{what} said: {texts:?}");
        }
        let Some(line) = texts.iter().find(|t| !t.contains("finite")) else {
            unreachable!("printed: {texts:?}");
        };
        let read: Vec<f32> = line
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        assert!(
            read.len() == 3 && read.iter().all(|n| n.is_finite()),
            "{line}"
        );
        assert!(read[0] > 9.0, "the velocity it had: {line}");
        assert!(read[1] < 0.0, "gravity as it was: {line}");
        let Some(cam) = scene.find("Cam") else {
            unreachable!("spawned");
        };
        let Some(c) = scene.get::<umbara_scene::components::Camera>(cam) else {
            unreachable!("added");
        };
        assert_eq!(c.viewport_x, 0.0);
    }

    /// A body's handle (`entity.rigidbody`, or `get_component("RigidBody")`) has its Rigid
    /// Body's fields too, and a character's its Character Controller's.
    #[test]
    fn body_handles_have_their_components_fields() {
        let dir = temp("bodyfields");
        let path = write(
            &dir,
            "floater.luau",
            r#"--!strict
local Floater = GameScript()
function Floater:start()
    local ball = Scene.spawn("Ball", "sphere")
    ball:add_component("RigidBody")
    ball:add_component("Collider")
    local body = ball:get_component("RigidBody")
    body.gravity_scale = 0
    ball.rigidbody.linear_damping = 0.5
    print(ball.rigidbody.gravity_scale, body.linear_damping, body.mass)
    print(body.body_type)
    local walker = Scene.spawn("Walker")
    walker.transform.position = vector.create(5, 0, 0)
    walker:add_component("CharacterController")
    local controller = walker:get_component("CharacterController")
    controller.slope_limit = 30
    print(walker.character.slope_limit, controller.is_grounded)
end
return Floater
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Floater", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("f"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..30 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        }
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["0  0.5  1", "Dynamic", "30  false"]);
        let Some(ball) = scene.find("Ball") else {
            unreachable!("spawned");
        };
        let p = transform_of(&scene, ball).position;
        assert!(p.y.abs() < 1e-3, "no gravity: {p}");
    }

    /// A road that is a mesh collider is there for a ray cast in the very first
    /// `physics_update`: the runtime asks for its mesh when it's made, and the host gives it
    /// before the first frame (as the players and the editor do each frame).
    #[test]
    fn mesh_colliders_are_there_for_the_first_fixed_update() {
        use umbara_scene::components::{Collider, ColliderShape};
        let dir = temp("firstray");
        let path = write(
            &dir,
            "wheel.luau",
            r#"--!strict
local Wheel = GameScript()
function Wheel:physics_update(dt: number)
    local hit = Physics.raycast(self.transform.position, vector.create(0, -1, 0), 10)
    Log.info(if hit then string.format("%.2f", hit.distance) else "none")
end
return Wheel
"#,
        );
        let mut scene = Scene::new("t");
        let road = scene.spawn("Road", None);
        scene.insert(road, MeshRenderer::with_mesh("builtin:cube"));
        scene.insert(
            road,
            Collider {
                shape: ColliderShape::Mesh,
                ..Default::default()
            },
        );
        let wheel = scene.spawn("Wheel", None);
        scene.set_transform(wheel, Transform::from_position(Vec3::new(0.0, 2.0, 0.0)));
        scene.insert(
            wheel,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("w"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        // The host, before the frame: the meshes colliders wait for.
        for r in rt.wanted_meshes() {
            if let Some(m) = umbara_assets::mesh::builtin(r.trim_start_matches("builtin:")) {
                rt.provide_mesh(&r, m);
            }
        }
        // A first frame a little longer than a fixed step: one step in it.
        rt.update(&mut scene, 0.025, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("1.50"), "{texts:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crate falls on a floor: its script hears the landing, casts a ray, pushes it.
    /// A character moved in `physics_update` moves by the fixed step: 2 cm a step at 50 steps a
    /// second is 1 m/s, however long the frame was.
    #[test]
    fn characters_moved_in_fixed_update_use_the_fixed_step() {
        use umbara_scene::components::CharacterController;
        let dir = temp("charstep");
        let path = write(
            &dir,
            "walker.luau",
            r#"--!strict
local Walker = GameScript()
function Walker:physics_update(dt: number)
    self.character:move(vector.create(0.02, 0, 0))
end
function Walker:update(dt: number)
    Log.info(math.round(self.character.velocity.x * 100) / 100)
end
return Walker
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Walker", None);
        scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 5.0, 0.0)));
        scene.insert(e, CharacterController::default());
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("w"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        // A long frame: five fixed steps in it.
        rt.update(&mut scene, 0.02, &Input::default());
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts.last().map(String::as_str), Some("1"), "{texts:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While playing, a script's fields are read as it has them (what it changed: its own
    /// numbers, a vector, an entity it found), and a field given a value from outside (the
    /// Inspector) is what the script reads in its next update.
    /// `integer = true`: the field says so to the Inspector, and the game reads whole numbers,
    /// its default's and the scene's alike; other numbers keep their fractions.
    #[test]
    fn integer_fields_read_whole_numbers() {
        let dir = temp("integer");
        let path = write(
            &dir,
            "aids.luau",
            r#"--!strict
local Aids = GameScript()
Aids.abs = Field(Range(3, 0, 5), { integer = true })
Aids.tc = Field(2.6, { integer = true })
Aids.grip = Field(1.65, { min = 0 })
function Aids:start()
    Log.info(string.format("%s %s %s", tostring(self.abs), tostring(self.tc), tostring(self.grip)))
end
return Aids
"#,
        );
        let fields = script_fields(&path);
        let Ok(fields) = fields else {
            unreachable!("{:?}", fields.err());
        };
        let of = |n: &str| fields.iter().find(|f| f.name == n);
        assert_eq!(
            of("abs").map(|f| (f.integer, f.range)),
            Some((true, Some((0.0, 5.0))))
        );
        assert_eq!(
            of("tc").map(|f| (f.integer, f.default.clone())),
            Some((true, ScriptValue::Number(3.0))),
            "its default, rounded"
        );
        assert_eq!(of("grip").map(|f| f.integer), Some(false));
        let mut scene = Scene::new("t");
        let e = scene.spawn("Car", None);
        let mut slot = ScriptSlot::new(ScriptRef::new("a"));
        slot.set_field("abs", ScriptValue::Number(4.4));
        scene.insert(e, Scripts { slots: vec![slot] });
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["4 3 1.65"]);
    }

    #[test]
    fn instance_fields_are_read_and_given_while_playing() {
        let dir = temp("livefields");
        let path = write(
            &dir,
            "counter.luau",
            r#"--!strict
local Counter = GameScript()
Counter.count = 0
Counter.step = 1
Counter.aim = vector.create(0, 0, 0)
Counter.other = Entity()
Counter.label = "start"
function Counter:update(dt: number)
    self.count += self.step
    self.aim = vector.create(self.count, 2, 3)
    self.other = self.entity
    Log.info(string.format("step %d", self.step))
end
return Counter
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Counter", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("c"))],
            },
        );
        let id = scene.id(e);
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..3 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        }
        let fields: HashMap<String, ScriptValue> = rt.instance_fields(id, 0).into_iter().collect();
        assert_eq!(
            fields.get("count"),
            Some(&ScriptValue::Number(3.0)),
            "{fields:?}"
        );
        assert_eq!(
            fields.get("aim"),
            Some(&ScriptValue::Vector(Vec3::new(3.0, 2.0, 3.0)))
        );
        assert_eq!(fields.get("other"), Some(&ScriptValue::Entity(Some(id))));
        assert_eq!(
            fields.get("label"),
            Some(&ScriptValue::Text("start".into())),
            "a default"
        );
        rt.set_instance_field(id, 0, "step", &ScriptValue::Number(10.0));
        rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts.last().map(String::as_str),
            Some("step 10"),
            "{texts:?}"
        );
        let fields: HashMap<String, ScriptValue> = rt.instance_fields(id, 0).into_iter().collect();
        assert_eq!(fields.get("count"), Some(&ScriptValue::Number(13.0)));
        assert!(
            rt.instance_fields(id, 1).is_empty(),
            "no script in that slot"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A body's centre of mass in the world is where the body is as the script sees it: where
    /// it's drawn in an update (a camera following it in post_update follows what's on screen,
    /// not the last step's pose, which shook it at 60 frames a second and 50 steps), where the
    /// physics has it in a physics_update.
    #[test]
    fn the_world_centre_of_mass_is_where_the_body_is_drawn() {
        use umbara_scene::components::{Collider, RigidBody};
        let dir = temp("comdrawn");
        let path = write(
            &dir,
            "faller.luau",
            r#"--!strict
local Faller = GameScript()
function Faller:physics_update(dt: number)
    if not self.rigidbody.exists then
        return
    end
    local off = self.rigidbody.world_center_of_mass.y - self.transform.position.y - 0.25
    Log.info(string.format("f %.6f", off))
end
function Faller:post_update(dt: number)
    if not self.rigidbody.exists then
        return
    end
    local off = self.rigidbody.world_center_of_mass.y - self.transform.position.y - 0.25
    Log.info(string.format("u %.6f", off))
end
return Faller
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Faller", None);
        scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 50.0, 0.0)));
        scene.insert(e, RigidBody::default());
        scene.insert(
            e,
            Collider {
                fit_to_mesh: false,
                // Its centre of mass a quarter of a metre above its pivot.
                center: Vec3::new(0.0, 0.25, 0.0),
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("faller"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..30 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        }
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        let offs: Vec<(String, f32)> = texts
            .iter()
            .filter_map(|t| {
                let (tag, v) = t.split_once(' ')?;
                Some((tag.to_owned(), v.trim().parse().ok()?))
            })
            .collect();
        assert!(
            offs.iter().filter(|(t, _)| t == "u").count() > 25,
            "{texts:?}"
        );
        assert!(
            offs.iter().filter(|(t, _)| t == "f").count() > 15,
            "{texts:?}"
        );
        for (tag, off) in &offs {
            assert!(
                off.abs() < 1e-3,
                "{tag}: {off} from the body as the script sees it"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A script's start reads its body as it is (its mass, inertia, centre of mass), before
    /// the first physics step made it: it read 0 until something set one of them.
    #[test]
    fn a_body_reads_as_it_is_in_start() {
        use umbara_scene::components::{Collider, RigidBody};
        let dir = temp("bodystart");
        let path = write(
            &dir,
            "weigher.luau",
            r#"--!strict
local Weigher = GameScript()
function Weigher:start()
    local rb = self.rigidbody
    Log.info(string.format("%.1f %s %.2f", rb.mass, tostring(rb.exists), rb.inertia.x))
end
return Weigher
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Crate", None);
        scene.insert(
            e,
            RigidBody {
                mass: 1540.0,
                ..RigidBody::default()
            },
        );
        scene.insert(
            e,
            Collider {
                fit_to_mesh: false,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("weigher"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts.len(), 1, "{texts:?}");
        let parts: Vec<&str> = texts[0].split_whitespace().collect();
        assert_eq!(parts.first().copied(), Some("1540.0"), "{texts:?}");
        assert_eq!(parts.get(1).copied(), Some("true"), "{texts:?}");
        assert!(
            parts
                .get(2)
                .and_then(|i| i.parse::<f32>().ok())
                .is_some_and(|i| i > 1.0),
            "its inertia: {texts:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `UI` makes interface from a script: a canvas, an image (anchored by a preset, with its
    /// effects), a text and a line (an arc's points, more added later, the oldest dropped);
    /// a wrong anchor or field is an error that says so.
    #[test]
    fn scripts_make_interface() {
        use umbara_scene::components::{Canvas, UiEffects, UiImage, UiLine, UiRect, UiText};
        let dir = temp("make-ui");
        let path = write(
            &dir,
            "hud.luau",
            r#"--!strict
local Hud = GameScript()
function Hud:start()
    local canvas = UI.canvas({ name = "HUD" })
    local panel = UI.image(canvas, {
        name = "Panel", anchor = "bottom_right", position = vector.create(-40, -30, 0),
        size = vector.create(300, 200, 0), color = Color(0, 0, 0), alpha = 0.5, corner_radius = 12,
        effects = { shadow = true },
    })
    UI.text(panel, { name = "Label", anchor = "stretch_top", size = vector.create(0, 40, 0), text = "Hola", font_size = 32 })
    local graph = UI.line(panel, {
        name = "Graph", anchor = "stretch", space = "Pixels", width = 4,
        points = UI.arc(vector.create(150, 100, 0), 80, 180, 360, 4),
    })
    for i = 1, 3 do
        UI.add_point(graph, vector.create(i, i, 0), 6)
    end
    local refused = 0
    for _, f in {
        function() UI.image(canvas, { anchor = "middle" }) end,
        function() UI.text(canvas, { sparkle = 1 }) end,
        function() (UI :: any).image(nil, {}) end,
    } do
        if not pcall(f) then
            refused += 1
        end
    end
    Log.info(tostring(refused))
end
return Hud
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Maker", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("hud"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(texts, ["3"]);
        let canvas = scene
            .find("HUD")
            .unwrap_or_else(|| unreachable!("a canvas"));
        assert!(scene.get::<Canvas>(canvas).is_some());
        let panel = scene
            .find("Panel")
            .unwrap_or_else(|| unreachable!("the panel"));
        assert_eq!(scene.parent(panel), Some(canvas));
        let rect = scene.get::<UiRect>(panel).unwrap_or_default();
        assert_eq!(rect.anchor_min, glam::Vec2::ONE);
        assert_eq!(rect.pivot, glam::Vec2::ONE, "the preset's corner");
        assert_eq!(rect.position, glam::Vec2::new(-40.0, -30.0));
        let img = scene.get::<UiImage>(panel).unwrap_or_default();
        assert_eq!(
            (img.color.r, img.color.a, img.corner_radius),
            (0.0, 0.5, 12.0)
        );
        assert!(
            !img.raycast_target,
            "an image a script makes lets clicks through"
        );
        assert!(scene.get::<UiEffects>(panel).is_some_and(|fx| fx.shadow));
        let label = scene
            .find("Label")
            .unwrap_or_else(|| unreachable!("the label"));
        let rect = scene.get::<UiRect>(label).unwrap_or_default();
        assert_eq!(
            (rect.anchor_min, rect.anchor_max),
            (glam::Vec2::ZERO, glam::Vec2::X)
        );
        assert_eq!(rect.size, glam::Vec2::new(0.0, 40.0));
        let text = scene.get::<UiText>(label).unwrap_or_default();
        assert_eq!((text.text.as_str(), text.font_size), ("Hola", 32.0));
        let graph = scene
            .find("Graph")
            .unwrap_or_else(|| unreachable!("the graph"));
        let line = scene.get::<UiLine>(graph).unwrap_or_default();
        assert_eq!(line.space, umbara_scene::components::UiLineSpace::Pixels);
        assert_eq!(
            line.points.len(),
            6,
            "an arc's 5 and 3 more, the oldest 2 dropped"
        );
        assert!(
            (line.points[0] - glam::Vec2::new(150.0, 20.0)).length() < 1e-3,
            "{:?}",
            line.points[0]
        );
        assert_eq!(line.points[5], glam::Vec2::new(3.0, 3.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `Input.rumble` asks the host to shake a gamepad: strengths kept between 0 and 1, the
    /// weak motor as strong as the strong one unless told, a tenth of a second unless told,
    /// player 1's gamepad unless told; taken once.
    #[test]
    fn rumble_asks_the_host_to_shake_a_gamepad() {
        let dir = temp("rumble");
        let path = write(
            &dir,
            "shaker.luau",
            r#"--!strict
local Shaker = GameScript()
function Shaker:update(dt: number)
    Input.rumble(0.5)
    Input.rumble(2, 0.25, 1.5, 2)
end
return Shaker
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Pad", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("shaker"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        assert_eq!(
            rt.take_rumbles(),
            vec![
                Rumble {
                    pad: 0,
                    strong: 0.5,
                    weak: 0.5,
                    seconds: 0.1
                },
                Rumble {
                    pad: 1,
                    strong: 1.0,
                    weak: 0.25,
                    seconds: 1.5
                },
            ]
        );
        assert!(rt.take_rumbles().is_empty(), "taken once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A body drawn between steps: fixed updates read where the physics has it (a free fall
    /// moves by a steadily growing step), updates read where it's drawn, and a move made in
    /// an update stays.
    #[test]
    fn fixed_updates_read_the_physics_pose_of_interpolated_bodies() {
        use umbara_scene::components::{Collider, RigidBody};
        let dir = temp("interp");
        let path = write(
            &dir,
            "faller.luau",
            r#"--!strict
local Faller = GameScript()
Faller.frames = 0
function Faller:physics_update(dt: number)
    Log.info(string.format("f %.6f", self.transform.position.y))
end
function Faller:update(dt: number)
    self.frames += 1
    if self.frames == 30 then
        self.transform.position = vector.create(0, 100, 0)
    end
    Log.info(string.format("u %.6f", self.transform.position.y))
end
return Faller
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Faller", None);
        scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 50.0, 0.0)));
        scene.insert(e, RigidBody::default());
        scene.insert(
            e,
            Collider {
                fit_to_mesh: false,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("faller"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let mut drawn = Vec::new();
        for _ in 0..30 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
            drawn.push(transform_of(&scene, e).position.y);
        }
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        let read = |tag: &str| -> Vec<f32> {
            texts
                .iter()
                .filter_map(|t| t.strip_prefix(tag))
                .filter_map(|v| v.trim().parse().ok())
                .collect()
        };
        let fixed = read("f ");
        assert!(fixed.len() > 15, "{texts:?}");
        // Free fall in steps of 0.02 s: each step's drop grows by g·dt² (3.9 mm).
        let drops: Vec<f32> = fixed.windows(2).map(|w| w[0] - w[1]).collect();
        for w in drops.windows(2).skip(1) {
            let grow = w[1] - w[0];
            assert!(
                (grow - 9.81 * 0.02 * 0.02).abs() < 5e-4,
                "uneven steps (a drawn pose read?): {drops:?}"
            );
        }
        // Updates see what's drawn; the last one moved it, and it stayed.
        let updates = read("u ");
        for (u, d) in updates.iter().zip(&drawn).take(29) {
            assert!((u - d).abs() < 1e-4, "update read {u}, drawn {d}");
        }
        assert!(
            (drawn[29] - 100.0).abs() < 1e-4,
            "the move was undone: {}",
            drawn[29]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two scripts require one module (from another folder, which requires its neighbour):
    /// it runs once, and both get the same table. A loop and a missing module are errors that
    /// say what was asked.
    #[test]
    fn scripts_share_code_through_required_modules() {
        struct Source(HashMap<&'static str, &'static str>);
        impl ScriptSource for Source {
            fn script(&self, guid: &str) -> Result<ScriptCode, String> {
                self.modules()
                    .into_iter()
                    .find(|c| c.name == guid)
                    .ok_or_else(|| format!("no {guid}"))
            }
            fn modules(&self) -> Vec<ScriptCode> {
                self.0
                    .iter()
                    .map(|(name, code)| ScriptCode {
                        name: (*name).to_owned(),
                        code: code.as_bytes().to_vec(),
                        file: None,
                    })
                    .collect()
            }
        }
        let source = Source(HashMap::from([
            (
                "Scripts/Shared/Maths.luau",
                "local Clamp = require(\"./Clamp\")\nlocal M = { runs = 0 }\nM.runs += 1\nM.clamp01 = function(x) return Clamp(x, 0, 1) end\nreturn M\n",
            ),
            (
                "Scripts/Shared/Clamp.luau",
                "return function(x, a, b) return math.max(a, math.min(b, x)) end\n",
            ),
            (
                "Scripts/Cars/A.luau",
                "local Maths = require(\"../Shared/Maths\")\nlocal A = GameScript()\nfunction A:start()\n    Log.info(\"A\", Maths.clamp01(3), Maths.runs)\n    Maths.seen = \"A\"\nend\nreturn A\n",
            ),
            (
                "Scripts/B.luau",
                "local Maths = require(\"./Shared/Maths.luau\")\nlocal B = GameScript()\nfunction B:update()\n    Log.info(\"B\", Maths.clamp01(-2), Maths.runs, Maths.seen)\n    local ok, e = pcall(require, \"./Nope\")\n    Log.info(ok, string.find(tostring(e), \"Scripts/Nope.luau\", 1, true) ~= nil)\n    local ok2, e2 = pcall(require, \"./Loop\")\n    Log.info(ok2, string.find(tostring(e2), \"requires itself\", 1, true) ~= nil)\nend\nreturn B\n",
            ),
            ("Scripts/Loop.luau", "return require(\"./Loop\")\n"),
        ]));
        let mut scene = Scene::new("t");
        for (name, script) in [("A", "Scripts/Cars/A.luau"), ("B", "Scripts/B.luau")] {
            let e = scene.spawn(name, None);
            scene.insert(
                e,
                Scripts {
                    slots: vec![ScriptSlot::new(ScriptRef::new(script))],
                },
            );
        }
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.0, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            ["A  1  1", "B  0  1  A", "false  true", "false  true"],
            "{texts:?}"
        );
    }

    /// Loading another scene (the same one again too) with nothing living on starts the
    /// scripts over as on a first load: the modules they require run again, so what a module
    /// kept (a count, something it found in the last scene) is new, and so do the classes of
    /// scripts no entity had (`add_component` by name). With something living on
    /// (`Scene.dont_destroy`) they're kept: what lived on still holds them.
    #[test]
    fn modules_start_over_with_a_new_scene_unless_something_lives_on() {
        struct Source(HashMap<&'static str, &'static str>);
        impl ScriptSource for Source {
            fn script(&self, guid: &str) -> Result<ScriptCode, String> {
                self.modules()
                    .into_iter()
                    .find(|c| c.name == guid)
                    .ok_or_else(|| format!("no {guid}"))
            }
            fn modules(&self) -> Vec<ScriptCode> {
                self.0
                    .iter()
                    .map(|(name, code)| ScriptCode {
                        name: (*name).to_owned(),
                        code: code.as_bytes().to_vec(),
                        file: None,
                    })
                    .collect()
            }
            fn scripts(&self) -> Vec<(String, ScriptCode)> {
                self.modules()
                    .into_iter()
                    .map(|c| (c.name.clone(), c))
                    .collect()
            }
        }
        let source = Source(HashMap::from([
            (
                "Scripts/Count.luau",
                "local M = { n = 0 }
return M
",
            ),
            (
                "Scripts/Tally.luau",
                "local M = { n = 0 }
return M
",
            ),
            (
                "Scripts/Lazy.luau",
                "local Tally = require(\"./Tally\")
local L = GameScript()
function L:start()
    Tally.n += 10
    Log.info(\"lazy\", Tally.n)
end
return L
",
            ),
            (
                "Scripts/Adder.luau",
                "local A = GameScript()
function A:start()
    self.entity:add_component(\"Lazy\")
end
return A
",
            ),
            (
                "Scripts/Counter.luau",
                "local Count = require(\"./Count\")
local C = GameScript()
function C:start()
    Count.n += 1
    Log.info(\"count\", Count.n)
end
return C
",
            ),
        ]));
        let level = || {
            let mut scene = Scene::new("Level");
            for (name, script) in [
                ("Counter", "Scripts/Counter.luau"),
                ("Adder", "Scripts/Adder.luau"),
            ] {
                let e = scene.spawn(name, None);
                scene.insert(
                    e,
                    Scripts {
                        slots: vec![ScriptSlot::new(ScriptRef::new(script))],
                    },
                );
            }
            scene
        };
        let mut scene = level();
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let none = Input::default();
        rt.update(&mut scene, 0.1, &none);
        rt.update(&mut scene, 0.1, &none);
        // the same scene again: started over
        rt.change_scene(&mut scene, level(), &source);
        rt.update(&mut scene, 0.1, &none);
        rt.update(&mut scene, 0.1, &none);
        // something lives on: kept
        let Some(c) = scene.find("Counter") else {
            unreachable!("the counter");
        };
        scene.insert(c, umbara_scene::Persistent);
        rt.change_scene(&mut scene, level(), &source);
        rt.update(&mut scene, 0.1, &none);
        rt.update(&mut scene, 0.1, &none);
        rt.update(&mut scene, 0.1, &none);
        rt.update(&mut scene, 0.1, &none);
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        let lazy: Vec<&String> = texts.iter().filter(|t| t.starts_with("lazy")).collect();
        let count: Vec<&String> = texts.iter().filter(|t| t.starts_with("count")).collect();
        assert_eq!(count, ["count  1", "count  1", "count  2"], "{texts:?}");
        assert_eq!(lazy, ["lazy  10", "lazy  10", "lazy  20"], "{texts:?}");
    }

    /// Quaternions in scripts: made as the transform's Euler angles say, composed, turning
    /// vectors and blending; a child of a turned, scaled parent sets and reads its rotation in
    /// the world and moves points and directions between its space and the world's.
    #[test]
    fn scripts_turn_with_quaternions_and_map_points() {
        let dir = temp("quat");
        let path = write(
            &dir,
            "q.luau",
            r#"--!strict
local Q = GameScript()
local function n(x: number): number
    return if math.abs(x) < 0.005 then 0 else x
end
local function r(v: vector): string
    return string.format("%.2f %.2f %.2f", n(v.x), n(v.y), n(v.z))
end
function Q:start()
    local t = self.transform
    t.rotation = vector.create(10, 20, 30)
    local q = Quat.from_euler(vector.create(10, 20, 30))
    Log.info("same", Quat.angle(q, t.quaternion) < 0.01, r(t.quaternion:to_euler()))
    Log.info("turn", r(Quat.angle_axis(90, vector.create(0, 1, 0)) * vector.create(0, 0, -1)))
    local a = Quat.angle_axis(30, vector.create(0, 1, 0))
    Log.info("compose", math.round(Quat.angle(Quat.identity, a * a)), math.round(Quat.angle(Quat.identity, Quat.slerp(Quat.identity, a * a, 0.5))))
    Log.info("inverse", math.round(Quat.angle(Quat.identity, a * a:inverse())))
    t.world_quaternion = Quat.look_rotation(vector.create(1, 0, 0))
    Log.info("world", r(t.forward), r(t.world_rotation))
    t.world_rotation = vector.create(0, 0, 0)
    Log.info("level", r(t.forward))
    local p = vector.create(1, 2, 3)
    Log.info("points", r(t:inverse_transform_point(t:transform_point(p))), r(t:inverse_transform_point(t.world_position)))
    Log.info("dirs", r(t:transform_direction(vector.create(0, 0, -1))), r(t:transform_vector(vector.create(0, 0, -1))))
    Log.info("towards", math.round(Quat.angle(Quat.identity, Quat.rotate_towards(Quat.identity, a * a, 10))))
end
return Q
"#,
        );
        let mut scene = Scene::new("t");
        let parent = scene.spawn("Parent", None);
        scene.set_transform(
            parent,
            Transform {
                position: Vec3::new(5.0, 0.0, 0.0),
                rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                scale: Vec3::splat(2.0),
            },
        );
        let e = scene.spawn("Child", Some(parent));
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("q"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.0, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            [
                "same  true  10.00 20.00 30.00",
                "turn  -1.00 0.00 0.00",
                "compose  60  30",
                "inverse  0",
                "world  1.00 0.00 0.00  0.00 -90.00 0.00",
                "level  0.00 0.00 -1.00",
                "points  1.00 2.00 3.00  0.00 0.00 0.00",
                "dirs  0.00 0.00 -1.00  0.00 0.00 -2.00",
                "towards  10",
            ],
            "{texts:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The maths scripts would otherwise rewrite: springs, angles, projections, colours,
    /// seeded random numbers, planes and boxes.
    #[test]
    fn scripts_do_their_maths_with_the_helpers() {
        let (mut scene, _, mut rt) = probe(
            "maths",
            r##"--!strict
local P = GameScript()
local function r(v: vector): string
    return string.format("%.2f %.2f %.2f", v.x, v.y, v.z)
end
function P:start()
    Log.info("towards", Maths.move_towards(0, 10, 3), r(Maths.move_towards(vector.zero, vector.create(10, 0, 0), 4)))
    Log.info("angles", Maths.delta_angle(350, 10), Maths.lerp_angle(350, 10, 0.5), Maths.move_towards_angle(350, 10, 5))
    Log.info("loops", Maths.wrap(7, 5), Maths.ping_pong(7, 5), Maths.inverse_lerp(10, 20, 15), Maths.smooth_step(0, 1, 0.5))
    local x, v = 0, 0
    for _ = 1, 120 do
        x, v = Maths.smooth_damp(x, 10, v, 0.2, nil, 1 / 60)
    end
    local p, pv = vector.zero, vector.zero
    for _ = 1, 120 do
        p, pv = Maths.smooth_damp(p, vector.create(0, 0, 5), pv, 0.2, nil, 1 / 60)
    end
    Log.info("spring", math.round(x * 100) / 100, r(p))
    local d = vector.create(3, 4, 0)
    Log.info("vectors", r(Maths.project(d, vector.create(1, 0, 0))), r(Maths.project_on_plane(d, vector.create(1, 0, 0))), r(Maths.reflect(vector.create(1, -1, 0), vector.create(0, 1, 0))))
    Log.info("turns", Maths.angle(vector.create(1, 0, 0), vector.create(0, 0, -1)), Maths.signed_angle(vector.create(1, 0, 0), vector.create(0, 0, -1), vector.create(0, 1, 0)), Maths.signed_angle(vector.create(1, 0, 0), vector.create(0, 0, 1), vector.create(0, 1, 0)))
    Log.info("limits", r(Maths.clamp_magnitude(d, 1)), Maths.distance(vector.zero, d), Maths.approximately(0.1 + 0.2, 0.3))
    local h, s, val = Maths.to_hsv(Maths.hsv(0.5, 1, 1))
    Log.info("colours", r(Maths.hex("#ff8000")), Maths.to_hex(vector.create(1, 0.5, 0)), h, s, val)
    local a, b = Random.new(42), Random.new(42)
    local same = true
    for _ = 1, 50 do
        local i = a.integer(1, 6)
        same = same and i == b.integer(1, 6) and i >= 1 and i <= 6
        same = same and vector.magnitude(a.inside_unit_sphere()) <= 1
        b.inside_unit_sphere()
    end
    Random.seed(3)
    local first = Random.value()
    Random.seed(3)
    Log.info("random", same, first == Random.value(), #Random.shuffle({ 1, 2, 3, 4 }), Random.pick({ "x" }))
    local floor = Plane.new(vector.create(0, 1, 0), vector.create(0, 1, 0))
    Log.info("plane", floor:raycast(vector.create(0, 5, 0), vector.create(0, -1, 0)), floor:distance_to(vector.zero), r(floor:closest_point(vector.create(2, 7, 3))), floor:side(vector.create(0, 3, 0)))
    local box = Bounds.new(vector.zero, vector.create(2, 2, 2))
    local big = box:encapsulate(vector.create(4, 0, 0))
    Log.info("bounds", r(big.center), r(big.size), box:contains(vector.create(0.5, 0, 0)), box:raycast(vector.create(-5, 0, 0), vector.create(1, 0, 0)), box:intersects(Bounds.from_min_max(vector.create(1, 1, 1), vector.create(3, 3, 3))))
end
return P
"##,
        );
        rt.update(&mut scene, 0.0, &Input::default());
        assert_eq!(
            texts(&mut rt),
            [
                "towards  3  4.00 0.00 0.00",
                "angles  20  360  355",
                "loops  2  3  0.5  0.5",
                "spring  10  0.00 0.00 5.00",
                "vectors  3.00 0.00 0.00  0.00 4.00 0.00  1.00 1.00 0.00",
                "turns  90  90  -90",
                "limits  0.60 0.80 0.00  5  true",
                "colours  1.00 0.50 0.00  #ff8000  0.5  1  1",
                "random  true  true  4  x",
                "plane  4  -1  2.00 1.00 3.00  true",
                "bounds  1.50 0.00 0.00  5.00 2.00 2.00  true  4  true",
            ]
        );
    }

    /// A script gives its body a low centre of mass, its own inertia and its mass, and reads
    /// them back.
    #[test]
    fn scripts_set_a_bodys_centre_of_mass_and_inertia() {
        use umbara_scene::components::{Collider, RigidBody};
        let dir = temp("com");
        let path = write(
            &dir,
            "car.luau",
            r#"--!strict
local Car = GameScript()
function Car:start()
    local rb = self.rigidbody
    Log.info("auto", rb.center_of_mass.y)
    rb.center_of_mass = vector.create(0, -0.25, 0.5)
    rb.inertia = vector.create(2, 3, 4)
    Log.info("own", rb.center_of_mass.y, rb.center_of_mass.z, rb.inertia.z, math.round(rb.world_center_of_mass.y * 100) / 100)
    rb.mass = 1300
    local ok = pcall(function() rb.mass = -1 end)
    Log.info("mass", rb.mass, ok)
end
return Car
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Car", None);
        scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 5.0, 0.0)));
        scene.insert(e, RigidBody::default());
        scene.insert(
            e,
            Collider {
                fit_to_mesh: false,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("car"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.0, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            ["auto  0", "own  -0.25  0.5  4  4.75", "mass  1300  false"],
            "{texts:?}"
        );
        let rb = scene.get::<RigidBody>(e).unwrap_or_default();
        assert_eq!(rb.mass, 1300.0);
        assert!(!rb.auto_center_of_mass && !rb.auto_inertia);
        assert_eq!(rb.center_of_mass, Vec3::new(0.0, -0.25, 0.5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Scripts read the ground across two terrains side by side, and brush them: a raise on
    /// their edge lifts both alike, paint changes the layers' shares.
    #[test]
    fn scripts_read_and_shape_terrains() {
        use umbara_scene::components::{Terrain, TerrainDataRef};
        use umbara_scene::terrain::{self, TerrainData};
        let dir = temp("terrain");
        let path = write(
            &dir,
            "digger.luau",
            r#"--!strict
local Digger = GameScript()
function Digger:start()
    Log.info("flat", Terrain.height_at(4, 4), Terrain.height_at(40, 4))
    Log.info("raised", Terrain.raise(vector.create(16, 0, 8), 4, 2, 0))
    local a = Terrain.height_at(15.9, 8) :: number
    local b = Terrain.height_at(16.1, 8) :: number
    Log.info("seam", a > 1.9, math.abs(a - b) < 1e-3)
    Log.info("up", (Terrain.normal_at(4, 4) :: vector).y)
    Terrain.paint(vector.create(4, 0, 4), 3, "Rock", 1, 0)
    local w = Terrain.weights_at(4, 4) :: { number }
    Log.info("rock", w[2] > 0.9, w[1] < 0.1)
    local hit = Terrain.raycast(vector.create(17, 10, 8), vector.create(0, -1, 0))
    Log.info("hit", hit and hit.entity.name, hit and hit.point.y > 1.9)
end
return Digger
"#,
        );
        let mut scene = Scene::new("t");
        for (name, guid, x) in [
            ("West", "script-terrain-w", 0.0),
            ("East", "script-terrain-e", 16.0),
        ] {
            let e = scene.spawn(name, None);
            scene.set_transform(e, Transform::from_position(Vec3::new(x, 0.0, 0.0)));
            scene.insert(
                e,
                Terrain {
                    data: TerrainDataRef::new(guid),
                    ..Default::default()
                },
            );
            let mut d = TerrainData::new(17, Vec3::new(16.0, 10.0, 16.0), 16);
            d.layers.push(terrain::TerrainLayer {
                name: "Rock".into(),
                ..Default::default()
            });
            terrain::provide(guid, d);
        }
        let e = scene.spawn("Digger", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("digger"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.0, &Input::default());
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            [
                "flat  0  nil",
                "raised  true",
                "seam  true  true",
                "up  1",
                "rock  true  true",
                "hit  East  true"
            ],
            "{texts:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scripts_feel_and_use_physics() {
        use umbara_scene::components::{Collider, RigidBody};
        let dir = temp("physics");
        let path = write(
            &dir,
            "crate.luau",
            r#"--!strict
local Crate = GameScript()
Crate.landed = false
function Crate:on_collision_enter(c)
    if not self.landed then
        self.landed = true
        Log.info("landed on", c.entity.name, c.normal.y > 0.5, c.impulse > 0, c.relative_velocity.y > 1)
        local hit = Physics.raycast(vector.create(0, 10, 0), vector.create(0, -1, 0))
        Log.info("ray", hit and hit.entity.name, #Physics.overlap_sphere(vector.create(0, 0.5, 0), 0.1))
        self.rigidbody:add_force(vector.create(0, 0, 5), "velocity_change")
    end
end
function Crate:on_trigger_enter(other)
    Log.info("trigger", other.name)
end
return Crate
"#,
        );
        let mut scene = Scene::new("t");
        let ground = scene.spawn("Ground", None);
        scene.set_transform(ground, Transform::from_position(Vec3::new(0.0, -0.5, 0.0)));
        scene.insert(
            ground,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(20.0, 1.0, 20.0),
                ..Default::default()
            },
        );
        let zone = scene.spawn("Zone", None);
        scene.set_transform(zone, Transform::from_position(Vec3::new(0.0, 2.0, 0.0)));
        scene.insert(
            zone,
            Collider {
                fit_to_mesh: false,
                is_trigger: true,
                ..Default::default()
            },
        );
        let c = scene.spawn("Crate", None);
        scene.set_transform(c, Transform::from_position(Vec3::new(0.0, 4.0, 0.0)));
        scene.insert(c, RigidBody::default());
        scene.insert(
            c,
            Collider {
                fit_to_mesh: false,
                ..Default::default()
            },
        );
        scene.insert(
            c,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("crate"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..120 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        }
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            [
                "trigger  Zone",
                "landed on  Ground  true  true  true",
                "ray  Crate  1"
            ],
            "{texts:?}"
        );
        let p = transform_of(&scene, c).position;
        assert!(p.y < 0.6 && p.z > 0.5, "landed, then pushed along +Z: {p}");
        assert!(rt.physics_stats().bodies >= 3);
    }

    /// Fades and buses become commands for the audio engine; scripts read back what they
    /// set; time's scale goes to the host.
    /// Shape casts and checks, collisions ignored while playing, and what a character runs
    /// into as it moves.
    #[test]
    fn scripts_cast_shapes_ignore_collisions_and_hear_their_characters_hits() {
        use umbara_scene::components::{CharacterController, Collider, RigidBody};
        let dir = temp("physics_more");
        let path = write(
            &dir,
            "walker.luau",
            r#"--!strict
local W = GameScript()
W.crate = Entity()
W.ground = Entity()
W.hit_wall = false
W.logged_move = false
function W:start()
    local down = vector.create(0, -1, 0)
    local b = Physics.boxcast(vector.create(5, 5, 5), vector.create(1, 0.5, 1), down)
    local c = Physics.capsulecast(vector.create(4, 3, 5), vector.create(6, 3, 5), 0.5, down, 10)
    Log.info("casts", b and b.entity.name, b and math.round(b.distance * 10) / 10, c and math.round(c.distance * 10) / 10, b and b.normal.y)
    local l = Physics.linecast(vector.create(5, 3, 5), vector.create(5, -3, 5))
    Log.info("line", l and l.entity.name, Physics.linecast(vector.create(5, 3, 5), vector.create(5, 1, 5)) == nil)
    Log.info("checks", Physics.check_sphere(vector.create(5, 0, 5), 0.2), Physics.check_box(vector.create(5, 2, 5), vector.one * 0.5, Quat.identity), Physics.check_capsule(vector.create(5, -1, 5), vector.create(5, 1, 5), 0.2), #Physics.overlap_capsule(vector.create(5, -1, 5), vector.create(5, 1, 5), 0.2))
    Physics.ignore_collision(self.crate, self.ground)
    Log.info("ignoring", Physics.is_ignoring(self.ground, self.crate), Physics.layers_collide(0, 3))
    Physics.ignore_layer_collision(0, 3)
    Log.info("layers", Physics.layers_collide(3, 0))
    Physics.ignore_layer_collision(0, 3, false)
end
function W:physics_update(dt: number)
    local m = self.character:move(vector.create(4 * dt, -1 * dt, 0))
    if m.sides and not self.logged_move then
        self.logged_move = true
        Log.info("move", m.below, m.above, m.sides, self.character.collision_flags.sides)
    end
end
function W:on_controller_hit(hit: ControllerHit)
    if hit.entity.name == "Wall" and not self.hit_wall then
        self.hit_wall = true
        Log.info("hit", hit.entity.name, hit.normal.x < -0.9, hit.move_direction.x > 0.9)
    end
end
return W
"#,
        );
        let mut scene = Scene::new("t");
        let ground = scene.spawn("Ground", None);
        scene.set_transform(ground, Transform::from_position(Vec3::new(0.0, -0.5, 0.0)));
        scene.insert(
            ground,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(40.0, 1.0, 40.0),
                ..Default::default()
            },
        );
        let wall = scene.spawn("Wall", None);
        scene.set_transform(wall, Transform::from_position(Vec3::new(2.0, 1.0, 0.0)));
        scene.insert(
            wall,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(1.0, 2.0, 4.0),
                ..Default::default()
            },
        );
        let c = scene.spawn("Crate", None);
        scene.set_transform(c, Transform::from_position(Vec3::new(-5.0, 1.0, -5.0)));
        scene.insert(c, RigidBody::default());
        scene.insert(
            c,
            Collider {
                fit_to_mesh: false,
                ..Default::default()
            },
        );
        let w = scene.spawn("Walker", None);
        scene.set_transform(w, Transform::from_position(Vec3::new(0.0, 0.05, 0.0)));
        scene.insert(w, CharacterController::default());
        let mut slot = ScriptSlot::new(ScriptRef::new("walker"));
        for (name, e) in [("crate", c), ("ground", ground)] {
            slot.fields.push(umbara_scene::components::ScriptField {
                name: name.into(),
                value: ScriptValue::Entity(Some(scene.id(e))),
            });
        }
        scene.insert(w, Scripts { slots: vec![slot] });
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..90 {
            rt.update(&mut scene, 1.0 / 60.0, &Input::default());
        }
        let texts: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(
            texts,
            [
                "casts  Ground  4.5  2.5  1",
                "line  Ground  true",
                "checks  true  false  true  1",
                "ignoring  true  true",
                "layers  false",
                "hit  Wall  true  true",
                "move  true  false  true  true",
            ],
            "{texts:?}"
        );
        assert!(
            transform_of(&scene, c).position.y < -2.0,
            "the crate fell through"
        );
        assert!(
            transform_of(&scene, w).position.x < 1.5,
            "the wall stopped the walker"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What scripts learn of the application and the window and ask of them; the
    /// application's events.
    #[test]
    fn scripts_ask_the_host_for_the_window_and_hear_the_application() {
        let (mut scene, _, mut rt) = probe(
            "app",
            r#"--!strict
local P = GameScript()
function P:start()
    Log.info("app", App.platform == "windows" or App.platform == "linux" or App.platform == "macos", App.is_editor, App.name, App.version, App.language)
    local r = Screen.resolution
    Log.info("screen", r.width, r.height, Screen.fullscreen, Screen.dpi_scale, #Screen.resolutions(), Screen.resolutions()[1].width)
    App.target_fps = 30
    Screen.fullscreen = true
    Log.info("asked", App.target_fps, Screen.fullscreen)
end
function P:update(dt: number)
    if Input.key_pressed("r") then
        Screen.set_resolution(800, 600, false)
    elseif Input.key_pressed("q") then
        App.quit()
    end
    Log.info("update")
end
function P:on_application_focus(focused: boolean)
    Log.info("focus", focused)
end
function P:on_application_pause(paused: boolean)
    Log.info("pause", paused)
end
function P:on_application_quit()
    Log.info("quit")
end
return P
"#,
        );
        rt.set_app_info(app::AppInfo {
            editor: false,
            name: "Racer".into(),
            version: "1.2".into(),
            language: "es-ES".into(),
        });
        let mode = |width, height| app::Resolution {
            width,
            height,
            refresh_rate: 60.0,
        };
        rt.set_window(app::WindowInfo {
            fullscreen: false,
            size: [1280, 720],
            scale: 1.5,
            refresh_rate: 60.0,
            resolutions: vec![mode(1920, 1080), mode(1280, 720)],
            hdr: false,
        });
        rt.update(&mut scene, 0.016, &Input::default());
        assert_eq!(
            texts(&mut rt),
            [
                "app  true  false  Racer  1.2  es-ES",
                "screen  1280  720  false  1.5  2  1920",
                "asked  30  true",
                "update",
            ]
        );
        assert_eq!(rt.target_fps(), Some(30.0));
        assert_eq!(
            rt.take_window_request(),
            Some(app::WindowRequest {
                fullscreen: Some(true),
                size: None
            })
        );
        assert_eq!(rt.take_window_request(), None, "asked once");
        let mut input = Input::default();
        input.pressed.insert("r".to_owned());
        rt.app_event(app::AppEvent::Focus(false));
        rt.app_event(app::AppEvent::Focus(false));
        rt.app_event(app::AppEvent::Pause(true));
        rt.update(&mut scene, 0.016, &input);
        assert_eq!(texts(&mut rt), ["focus  false", "pause  true", "update"]);
        assert_eq!(
            rt.take_window_request(),
            Some(app::WindowRequest {
                fullscreen: Some(false),
                size: Some([800, 600])
            })
        );
        // The next scene's runtime carries on as this one left it.
        let state = rt.app();
        assert!(!state.focused && state.paused && state.target_fps == 30.0);
        let mut input = Input::default();
        input.pressed.insert("q".to_owned());
        rt.update(&mut scene, 0.016, &input);
        assert!(rt.quit_requested());
        let _ = texts(&mut rt);
        rt.quit(&mut scene);
        assert_eq!(texts(&mut rt), ["quit"], "no update while quitting");
    }

    /// Lines scripts draw last their frame, or as long as they're told.
    #[test]
    fn scripts_draw_debug_lines_for_a_frame_or_longer() {
        let (mut scene, _, mut rt) = probe(
            "debug",
            r#"--!strict
local P = GameScript()
function P:update(dt: number)
    if Time.frame == 1 then
        Debug.draw_line(vector.zero, vector.create(1, 0, 0), Color(1, 0, 0))
        Debug.draw_ray(vector.zero, vector.create(0, 2, 0), nil, 0.5)
        Debug.draw_box(vector.zero, vector.one, Quat.identity)
        Debug.draw_sphere(vector.zero, 1)
        Debug.draw_capsule(vector.zero, vector.create(0, 2, 0), 0.5)
    end
end
return P
"#,
        );
        rt.update(&mut scene, 0.1, &Input::default());
        let lines = rt.debug_lines();
        assert_eq!(lines[0].to, Vec3::X);
        assert_eq!(lines[0].color, Vec3::X, "a colour made at run time");
        assert_eq!(lines[1].to, Vec3::new(0.0, 2.0, 0.0));
        assert_eq!(lines[1].color, Vec3::ONE, "white unless said");
        assert!(lines.len() > 2 + 12 + 96, "{}", lines.len());
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(rt.debug_lines().len(), 1, "only the ray lasts");
        for _ in 0..5 {
            rt.update(&mut scene, 0.1, &Input::default());
        }
        assert!(rt.debug_lines().is_empty());
        assert!(texts(&mut rt).is_empty());
    }

    /// A renderer's own material values, and every material's, as scripts set them (the
    /// hierarchy left as it is).
    /// NaN and infinities from scripts reach no material and no volume: each said once, the
    /// value left as it was.
    #[test]
    fn materials_and_volumes_take_no_values_that_arent_finite() {
        use umbara_scene::MaterialOverrides;
        use umbara_scene::components::Volume;
        let (mut scene, e, mut rt) = probe(
            "notfinite",
            r#"--!strict
local P = GameScript()
function P:start()
    local r = self.renderer
    r:set_float("smoothness", 0/0)
    r:set_color("base_color", vector.create(math.huge, 0, 0), 1)
    r:set_float("glow", 1)
    self.post_volume.bloom.intensity = math.huge
end
return P
"#,
        );
        scene.insert(e, MeshRenderer::default());
        scene.insert(e, Volume::default());
        rt.update(&mut scene, 0.1, &Input::default());
        let said = texts(&mut rt);
        for what in [
            "material \"smoothness\"",
            "material \"base_color\"",
            "Volume bloom.intensity",
        ] {
            assert!(
                said.iter()
                    .any(|t| t.starts_with(what) && t.contains("finite")),
                "{what} said: {said:?}"
            );
        }
        let Some(o) = scene.get_ref::<MaterialOverrides>(e).map(|o| o.0.clone()) else {
            unreachable!("the renderer has its own values");
        };
        assert_eq!(o.get("smoothness"), None);
        assert_eq!(o.get("base_color"), None);
        assert!(o.get("glow").is_some(), "a finite one still set");
        let Some(v) = scene.get::<Volume>(e) else {
            unreachable!("added");
        };
        assert!(v.overrides.is_empty(), "{:?}", v.overrides);
    }

    #[test]
    fn scripts_set_material_properties_on_a_renderer_and_for_all() {
        use umbara_scene::{MaterialOverrides, ShaderValue};
        let (mut scene, e, mut rt) = probe(
            "material",
            r#"--!strict
local P = GameScript()
function P:start()
    local r = self.renderer
    r:set_color("base_color", vector.create(1, 0, 0), 0.5)
    r:set_float("smoothness", 0.75)
    r:set_bool("reflections", false)
    r:set_texture("base_map", "tex-guid")
    local c, a = r:get_property("base_color")
    Log.info("own", c.x, a, r:get_property("smoothness"), r:get_property("reflections"), r:get_property("base_map"), r:get_property("nothing"))
    r:clear_property("smoothness")
    Shader.set_global_float("wind", 2)
    Shader.set_global_vector("sun_dir", vector.create(0, 1, 0), 1)
    Log.info("globals", Shader.get_global("wind"), r.exists, Scene.spawn("Empty").renderer.exists)
end
function P:update()
    self.renderer:set_float("glow", 1)
end
return P
"#,
        );
        scene.insert(e, MeshRenderer::default());
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            texts(&mut rt),
            ["own  1  0.5  0.75  0  tex-guid", "globals  2  true  false"]
        );
        let Some(o) = scene.get_ref::<MaterialOverrides>(e).map(|o| o.0.clone()) else {
            unreachable!("the renderer has its own values");
        };
        assert_eq!(
            o.get("base_color"),
            Some(&ShaderValue::Color([1.0, 0.0, 0.0, 0.5]))
        );
        assert_eq!(o.get("smoothness"), None, "cleared");
        assert_eq!(o.get("reflections"), Some(&ShaderValue::Number(0.0)));
        assert_eq!(
            scene.shader_globals.get("sun_dir"),
            Some(&ShaderValue::Vector([0.0, 1.0, 0.0, 1.0]))
        );
        // Set every frame, the hierarchy unchanged: what's found by path stays found.
        let structure = scene.structure();
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(scene.structure(), structure);
        assert_eq!(
            scene
                .get_ref::<MaterialOverrides>(e)
                .and_then(|o| o.0.get("glow").cloned()),
            Some(ShaderValue::Number(1.0))
        );
    }

    /// What lives on when another scene takes over, scenes loaded on top of others and
    /// unloaded, and loads that take several frames.
    #[test]
    fn scenes_change_keep_what_lives_on_and_load_on_top_or_over_time() {
        let dir = temp("scenes");
        write(
            &dir,
            "music.luau",
            r#"--!strict
local M = GameScript()
M.frames = 0
function M:start()
    Scene.dont_destroy(self.entity)
    Log.info("music starts in", Scene.name)
end
function M:update()
    self.frames += 1
    if Input.key_pressed("n") then
        Log.info("music", self.frames, Scene.name)
        Scene.load("Level 2")
    elseif Input.key_pressed("a") then
        Scene.load_additive("Extra")
    elseif Input.key_pressed("l") then
        Log.info("loaded", table.concat(Scene.loaded(), ","), #Scene.find_all("Boss"))
        Scene.unload("Extra")
    elseif Input.key_pressed("s") then
        self._op = Scene.load_async("Level 3")
        self._op.allow_activation = false
    elseif self._op and not self._op.is_done then
        Log.info("progress", self._op.progress, self._op.allow_activation)
        self._op.allow_activation = true
    end
end
return M
"#,
        );
        write(
            &dir,
            "temp.luau",
            r#"local T = GameScript()
function T:start()
    Log.info("start", self.entity.name)
end
function T:on_destroy()
    Log.info("destroy", self.entity.name)
end
return T
"#,
        );
        let source = {
            let dir = dir.clone();
            move |guid: &str| ScriptCode::read(&dir.join(format!("{guid}.luau")), &dir)
        };
        let with_script = |scene: &mut Scene, name: &str, script: &str| {
            let e = scene.spawn(name, None);
            scene.insert(
                e,
                Scripts {
                    slots: vec![ScriptSlot::new(ScriptRef::new(script))],
                },
            );
            e
        };
        let mut scene = Scene::new("Level 1");
        let music = with_script(&mut scene, "Music", "music");
        let child = scene.spawn("Speaker", Some(music));
        let _ = child;
        with_script(&mut scene, "Crate", "temp");
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let key = |k: &str| {
            let mut input = Input::default();
            input.pressed.insert(k.to_owned());
            input
        };
        let none = Input::default();
        rt.update(&mut scene, 0.1, &none);
        rt.update(&mut scene, 0.1, &key("n"));
        let asked = rt.take_scene_requests();
        assert_eq!(
            asked,
            [SceneRequest {
                name: "Level 2".into(),
                additive: false,
                op: None
            }]
        );
        let mut next = Scene::new("Level 2");
        with_script(&mut next, "Boss", "temp");
        rt.change_scene(&mut scene, next, &source);
        assert_eq!(scene.name, "Level 2");
        let Some(m) = scene.find("Music") else {
            unreachable!("the music lives on");
        };
        assert_eq!(scene.children(m).len(), 1, "with what's under it");
        assert!(scene.find("Crate").is_none());
        rt.update(&mut scene, 0.1, &none);
        rt.update(&mut scene, 0.1, &key("a"));
        let asked = rt.take_scene_requests();
        assert!(asked[0].additive && asked[0].name == "Extra");
        let mut extra = Scene::new("Extra");
        with_script(&mut extra, "Boss", "temp");
        rt.add_scene(&mut scene, &extra, "Extra", &source);
        rt.update(&mut scene, 0.1, &key("l"));
        rt.update(&mut scene, 0.1, &none);
        let bosses = scene
            .walk()
            .into_iter()
            .filter(|&e| scene.name(e) == "Boss")
            .count();
        assert_eq!(bosses, 1, "the extra one went");
        rt.update(&mut scene, 0.1, &key("s"));
        let asked = rt.take_scene_requests();
        let Some(op) = asked[0].op else {
            unreachable!("a load over time");
        };
        rt.set_load_progress(op, 0.5);
        assert!(!rt.activation_allowed(op));
        rt.update(&mut scene, 0.1, &none);
        assert!(rt.activation_allowed(op), "the script let it go on");
        rt.change_scene(&mut scene, Scene::new("Level 3"), &source);
        rt.finish_load(op, None);
        rt.update(&mut scene, 0.1, &none);
        assert_eq!(
            texts(&mut rt),
            [
                "music starts in  Level 1",
                "start  Crate",
                "music  2  Level 1",
                "destroy  Crate",
                "start  Boss",
                "start  Boss",
                "loaded  Level 2,Extra  2",
                "destroy  Boss",
                "progress  0.5  false",
                "destroy  Boss",
            ]
        );
        assert!(scene.find("Music").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Scripts draw lines through points they set, and trails follow their entities.
    #[test]
    fn scripts_set_lines_points_and_clear_trails() {
        use umbara_scene::lines::{LineRenderer, TrailPoints, TrailRenderer};
        let (mut scene, e, mut rt) = probe(
            "lines",
            r#"--!strict
local P = GameScript()
function P:update(dt: number)
    if Time.frame == 1 then
        self.line.points = { vector.zero, vector.create(0, 1, 0) }
        self.line:set_point(3, vector.create(1, 1, 0))
        self.line.width = 0.5
        Log.info("line", self.line.point_count, self.line:get_point(2).y, self.line.color:evaluate(0).x, self.line.exists, self.trail.exists)
    end
    self.transform:translate(vector.create(1, 0, 0))
    if Time.frame == 4 then
        self.trail:clear()
    end
end
return P
"#,
        );
        scene.insert(e, LineRenderer::default());
        scene.insert(e, TrailRenderer::default());
        for _ in 0..3 {
            rt.update(&mut scene, 0.1, &Input::default());
        }
        assert_eq!(texts(&mut rt), ["line  3  1  1  true  true"]);
        let Some(l) = scene.get::<LineRenderer>(e) else {
            unreachable!("a line");
        };
        assert_eq!(l.points.len(), 3);
        assert_eq!(l.width, 0.5);
        let count = |s: &Scene| s.get::<TrailPoints>(e).map_or(0, |t| t.points.len());
        assert!(count(&scene) >= 3, "a point a frame, a meter apart");
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(count(&scene), 1, "cleared, then where it is now");
    }

    /// The pointer's events reach the first element up the hierarchy whose scripts hear
    /// them; scripts read and set the interface's focus.
    #[test]
    fn pointer_events_go_up_to_who_hears_them_and_scripts_move_the_focus() {
        let (mut scene, panel, mut rt) = probe(
            "pointer",
            r#"--!strict
local P = GameScript()
function P:on_drag(p: PointerEvent)
    Log.info("drag", p.delta.x, p.position.y)
end
function P:update()
    Log.info("ui", UI.focused and UI.focused.name, UI.hovered and UI.hovered.name, UI.pointer_over_ui)
    if Time.frame == 1 then
        UI.focus(self.entity)
    end
end
return P
"#,
        );
        let icon = scene.spawn("Icon", Some(panel));
        let (icon_id, panel_id) = (scene.id(icon), scene.id(panel));
        rt.set_ui_view(None, Some(icon_id), true);
        rt.ui_event(
            icon_id,
            "on_drag",
            UiArg::Pointer {
                x: 10.0,
                y: 20.0,
                dx: 3.0,
                dy: 0.0,
            },
        );
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            rt.take_focus_request(),
            Some(Some(panel_id)),
            "{:?}",
            rt.take_logs()
        );
        rt.set_ui_view(Some(panel_id), None, false);
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            texts(&mut rt),
            ["drag  3  20", "ui  nil  Icon  true", "ui  Box  nil  false"]
        );
    }

    /// Components and scripts found down and up the hierarchy and across the scene, and
    /// entities cloned with their scripts as they are now.
    #[test]
    fn scripts_find_components_around_them_and_clone_entities() {
        let dir = temp("lookup");
        write(
            &dir,
            "Boss.luau",
            r#"--!strict
local B = GameScript()
B.health = 10
function B:update()
    if Time.frame == 1 then
        self.health = 3
        local gun = self.entity:get_component_in_children("Gun")
        Log.info("down", gun and gun.entity.name, #self.entity:get_components_in_children("Gun"), self.entity:get_component_in_children("Light") ~= nil)
        Log.info("up", gun.entity:get_component_in_parent("Boss").health, gun.entity:get_component_in_parent("Gun").entity.name)
        local copy = self.entity:clone(vector.create(5, 0, 0))
        Log.info("copy", copy and copy.name, copy and copy.transform.position.x, copy and #copy.children)
        Log.info("copied", copy:get_component("Boss").health, #Scene.find_objects("Gun"))
    elseif Time.frame == 2 then
        Log.info("found", Scene.find_object("Boss").health, #Scene.find_objects("Boss"), #Scene.find_with_component("Light"))
    end
end
return B
"#,
        );
        write(
            &dir,
            "Gun.luau",
            r#"local G = GameScript()
return G
"#,
        );
        let source = {
            let dir = dir.clone();
            move |guid: &str| ScriptCode::read(&dir.join(format!("{guid}.luau")), &dir)
        };
        let mut scene = Scene::new("t");
        let boss = scene.spawn("Boss", None);
        scene.insert(
            boss,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("Boss"))],
            },
        );
        let arm = scene.spawn("Arm", Some(boss));
        let gun = scene.spawn("Cannon", Some(arm));
        scene.insert(
            gun,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("Gun"))],
            },
        );
        scene.insert(gun, umbara_scene::components::Light::default());
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            texts(&mut rt),
            [
                "down  Cannon  1  true",
                "up  3  Cannon",
                "copy  Boss  5  1",
                "copied  3  2",
                // The boss and its copy (whose health was copied as it was).
                "found  3  2  2",
                "found  3  2  2",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Scene.find_objects and find_object: the scripts on active entities, in hierarchy order
    /// (not in the order they were made), none under a switched-off parent.
    #[test]
    fn scripts_are_found_in_hierarchy_order() {
        let dir = temp("find_objects");
        write(
            &dir,
            "Probe.luau",
            r#"local P = GameScript()
function P:update()
    local names = {}
    for _, t in Scene.find_objects("Tag") do
        table.insert(names, t.entity.name)
    end
    Log.info(table.concat(names, " "), Scene.find_object("Tag").entity.name, Scene.find_object("Probe") == self, Scene.find_object("None"))
end
return P
"#,
        );
        write(&dir, "Tag.luau", "local T = GameScript()\nreturn T\n");
        let source = {
            let dir = dir.clone();
            move |guid: &str| ScriptCode::read(&dir.join(format!("{guid}.luau")), &dir)
        };
        let script = |name: &str| Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new(name))],
        };
        let mut scene = Scene::new("t");
        let second = scene.spawn("Second", None);
        scene.insert(second, script("Tag"));
        let off = scene.spawn("Off", None);
        let hidden = scene.spawn("Hidden", Some(off));
        scene.insert(hidden, script("Tag"));
        scene.set_active(off, false);
        let parent = scene.spawn("Parent", None);
        let third = scene.spawn("Third", Some(parent));
        scene.insert(third, script("Tag"));
        let first = scene.spawn("First", None);
        scene.insert(first, script("Tag"));
        assert!(scene.set_parent(first, None, Some(0)));
        let probe = scene.spawn("Probe", None);
        scene.insert(probe, script("Probe"));
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(texts(&mut rt), ["First Second Third  First  true  nil"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A wheel's script drives it and reads what it does.
    #[test]
    fn scripts_drive_wheels_and_read_them() {
        use umbara_scene::components::{Collider, RigidBody};
        use umbara_scene::wheel::WheelCollider;
        let dir = temp("wheels");
        let path = write(
            &dir,
            "drive.luau",
            r#"--!strict
local D = GameScript()
function D:start()
    -- Before its body's first step: off the ground, still.
    local w = self.wheel
    local p = w:get_world_pose()
    Log.info("new", w.is_grounded, w.rpm, w.compression, w.hit, math.round(p.y * 10) / 10)
end
function D:physics_update(dt: number)
    local w = self.wheel
    w.motor_torque = 300
    if Time.frame == 120 then
        local p, q = w:get_world_pose()
        local h = w.hit
        Log.info("wheel", w.is_grounded, w.rpm > 1, w.compression > 0, h and h.entity and h.entity.name, p.y < 1, q:to_euler().x ~= 0)
        Log.info("hit", h and h.force > 1000, h and math.abs(h.forward_slip) < 0.5, h and math.abs(h.sideways_slip) < 2, h and math.round(h.forward_dir.z), h and math.abs(h.sideways_dir.x) > 0.9)
    end
end
return D
"#,
        );
        let mut scene = Scene::new("t");
        let ground = scene.spawn("Ground", None);
        scene.set_transform(ground, Transform::from_position(Vec3::new(0.0, -0.5, 0.0)));
        scene.insert(
            ground,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(400.0, 1.0, 400.0),
                ..Default::default()
            },
        );
        let body = scene.spawn("Car", None);
        scene.set_transform(body, Transform::from_position(Vec3::new(0.0, 1.0, 0.0)));
        scene.insert(
            body,
            RigidBody {
                mass: 1000.0,
                ..Default::default()
            },
        );
        scene.insert(
            body,
            Collider {
                fit_to_mesh: false,
                size: Vec3::new(1.8, 0.5, 4.0),
                ..Default::default()
            },
        );
        for (x, z) in [(-0.9, -1.4), (0.9, -1.4), (-0.9, 1.4), (0.9, 1.4)] {
            let w = scene.spawn("Wheel", Some(body));
            scene.set_transform(w, Transform::from_position(Vec3::new(x, -0.2, z)));
            scene.insert(w, WheelCollider::default());
            scene.insert(
                w,
                Scripts {
                    slots: vec![ScriptSlot::new(ScriptRef::new("drive"))],
                },
            );
        }
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        for _ in 0..120 {
            rt.update(&mut scene, 1.0 / 50.0, &Input::default());
        }
        let logs = texts(&mut rt);
        assert_eq!(logs.len(), 12, "{logs:?}");
        assert!(
            logs[..4].iter().all(|l| l == "new  false  0  0  nil  0.8"),
            "{logs:?}"
        );
        assert!(
            logs[4..]
                .iter()
                .step_by(2)
                .all(|l| l == "wheel  true  true  true  Ground  true  true"),
            "{logs:?}"
        );
        assert!(
            logs[5..]
                .iter()
                .step_by(2)
                .all(|l| l == "hit  true  true  true  -1  true"),
            "{logs:?}"
        );
        assert!(
            transform_of(&scene, body).position.z < -0.5,
            "driven forward"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A script asks a realtime probe for a new capture.
    #[test]
    fn scripts_ask_realtime_probes_to_capture() {
        use umbara_scene::components::{ProbeRenders, ReflectionProbe};
        let (mut scene, e, mut rt) = probe(
            "probe-render",
            r#"local P = GameScript()
function P:update()
    self:get_component("Reflection Probe"):render()
end
return P
"#,
        );
        scene.insert(e, ReflectionProbe::default());
        rt.update(&mut scene, 0.1, &Input::default());
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(scene.get::<ProbeRenders>(e), Some(ProbeRenders(2)));
        assert!(texts(&mut rt).is_empty());
    }

    #[test]
    fn scripts_fade_sounds_and_set_buses() {
        use umbara_scene::audio::AudioCommand;
        use umbara_scene::components::AudioBus;
        let (mut scene, e, mut rt) = probe(
            "fades",
            r#"local P = {}
function P:start()
    self.audio:fade_in(2)
    self.audio:fade_to(0.5)
    self.audio:fade_out(0.25)
    Audio.set_bus_volume("music", 0.3, 1)
    print(Audio.get_bus_volume("music"), Audio.get_bus_volume("voice"))
    Time.time_scale = 0
end
return P
"#,
        );
        rt.update(&mut scene, 0.1, &Input::default());
        let id = scene.id(e);
        assert_eq!(
            rt.take_audio_commands(),
            vec![
                AudioCommand::FadeIn(id, 2.0),
                AudioCommand::Fade {
                    id,
                    to: 0.5,
                    seconds: 1.0,
                    stop: false
                },
                AudioCommand::Fade {
                    id,
                    to: 0.0,
                    seconds: 0.25,
                    stop: true
                },
                AudioCommand::Bus {
                    bus: AudioBus::Music,
                    volume: 0.3,
                    seconds: 1.0
                },
            ]
        );
        assert_eq!(texts(&mut rt), ["0.3  1"]);
        assert_eq!(rt.time_scale(), 0.0);
    }

    #[test]
    fn scripts_move_their_entity() {
        let dir = temp("run");
        let path = write(&dir, "mover.luau", MOVER);
        let mut scene = Scene::new("t");
        let e = scene.spawn("Box", None);
        let mut slot = ScriptSlot::new(ScriptRef::new("mover-guid"));
        slot.set_field("speed", ScriptValue::Number(4.0));
        scene.insert(e, Scripts { slots: vec![slot] });
        let source = |g: &str| {
            if g == "mover-guid" {
                ScriptCode::read(&path, &dir)
            } else {
                Err(format!("no {g}"))
            }
        };
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let mut input = Input::default();
        rt.update(&mut scene, 0.5, &input);
        assert!(
            transform_of(&scene, e)
                .position
                .abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-5)
        );
        let logs = rt.take_logs();
        assert_eq!(logs.first().map(|l| l.text.as_str()), Some("start  Box"));

        input.down.insert("space".into());
        rt.update(&mut scene, 0.5, &input);
        assert!(
            transform_of(&scene, e)
                .position
                .abs_diff_eq(Vec3::new(0.0, 10.0, 0.0), 1e-5)
        );
    }

    #[test]
    fn errors_are_reported_once_and_stop_the_script() {
        let dir = temp("error");
        let path = write(
            &dir,
            "bad.luau",
            "local B = {}\nfunction B:update(dt)\n  local x = nil\n  return x.y\nend\nreturn B\n",
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("E", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("bad"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let Ok(mut rt) = Runtime::new(&scene, &source) else {
            unreachable!()
        };
        rt.update(&mut scene, 0.1, &Input::default());
        rt.update(&mut scene, 0.1, &Input::default());
        let logs = rt.take_logs();
        assert_eq!(logs.len(), 1, "{logs:?}");
        assert!(logs[0].text.contains("bad.luau:4"), "{}", logs[0].text);
        assert_eq!(rt.instance_count(), 0);
    }

    const README_EXAMPLE: &str = r#"--!strict
local Rotator = GameScript()
Rotator.speed = 90.0
Rotator.axis = vector.create(0, 1, 0)

function Rotator:start()
    print("Rotating " .. self.entity.name)
end

function Rotator:update(dt: number)
    self.transform:rotate(self.axis * self.speed * dt)
    if Input.key_pressed("space") then
        Scene.spawn("Spawned", "sphere").transform.position = self.transform.position
    end
end

return Rotator
"#;

    /// The example in the README, from its file and compiled to bytecode as builds have it.
    #[test]
    fn the_readme_example_runs() {
        let dir = temp("readme");
        let path = write(&dir, "rotator.luau", README_EXAMPLE);
        let from_file = |_: &str| ScriptCode::read(&path, &dir);
        let compiled = |_: &str| {
            Ok(ScriptCode {
                name: "rotator.luau".to_owned(),
                code: compile(README_EXAMPLE.as_bytes(), "rotator.luau")?,
                file: None,
            })
        };
        run_readme_example(&from_file);
        run_readme_example(&compiled);
    }

    fn run_readme_example(source: &dyn ScriptSource) {
        let mut scene = Scene::new("t");
        let e = scene.spawn("Box", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("r"))],
            },
        );
        let Ok(mut rt) = Runtime::new(&scene, source) else {
            unreachable!()
        };
        let mut input = Input::default();
        input.pressed.insert("space".into());
        rt.update(&mut scene, 0.5, &input);
        let logs = rt.take_logs();
        assert!(logs.iter().all(|l| l.level == Level::Info), "{logs:?}");
        let spawned = scene.find("Spawned");
        assert!(spawned.is_some_and(|s| scene.has::<MeshRenderer>(s)));
        let (yaw, _, _) = transform_of(&scene, e).rotation.to_euler(EulerRot::YXZ);
        assert!(
            (yaw.to_degrees() - 45.0).abs() < 0.01,
            "{}",
            yaw.to_degrees()
        );
    }

    #[test]
    fn inactive_entities_and_disabled_scripts_dont_run() {
        let dir = temp("inactive");
        let path = write(&dir, "mover.luau", MOVER);
        let mut scene = Scene::new("t");
        let e = scene.spawn("Box", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("m"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let Ok(mut rt) = Runtime::new(&scene, &source) else {
            unreachable!()
        };
        scene.set_active(e, false);
        rt.update(&mut scene, 0.5, &Input::default());
        assert_eq!(transform_of(&scene, e).position, Vec3::ZERO);
        scene.set_active(e, true);
        if let Some(mut s) = scene.get::<Scripts>(e) {
            s.slots[0].enabled = false;
            scene.insert(e, s);
        }
        rt.update(&mut scene, 0.5, &Input::default());
        assert_eq!(transform_of(&scene, e).position, Vec3::ZERO);
        if let Some(mut s) = scene.get::<Scripts>(e) {
            s.slots[0].enabled = true;
            scene.insert(e, s);
        }
        rt.update(&mut scene, 0.5, &Input::default());
        assert!(transform_of(&scene, e).position.x > 0.9);
    }

    /// Curves, gradients, layer masks and more assets as fields: what the inspector shows,
    /// and what an instance evaluates.
    #[test]
    fn curve_gradient_and_mask_fields_are_declared_and_evaluated() {
        use umbara_scene::curves::{Curve, CurveKey, Gradient};
        let dir = temp("curve-fields");
        let path = write(
            &dir,
            "jump.luau",
            r#"--!strict
local J = GameScript()
J.height = Curve({ { 0, 0 }, { 0.5, 2 }, { 1, 0 } }, true)
J.fade = Gradient({ { 0, Color(1, 0, 0), 1 }, { 1, Color(0, 0, 1), 0 } })
J.ground = LayerMask(5)
J.skin = Material()
J.body = Mesh()
J.label = Font()
J.brain = AnimatorController()
function J:start()
    local c, a = self.fade:evaluate(0.5)
    Log.info("curve", self.height:evaluate(0.5), self.height:evaluate(1), #self.height.keys, self.height.smooth)
    Log.info("gradient", c.x, c.z, a, self.ground)
    local made = Maths.curve({ { 0, 1 }, { 2, 3 } })
    local mixed = Maths.gradient({ { 0, Color(1, 0, 0) }, { 1, vector.create(0, 0, 1) } })
    Log.info("made", made:evaluate(1), Maths.gradient():evaluate(0.3).x, mixed:evaluate(0.5).x)
end
return J
"#,
        );
        let Ok(fields) = script_fields(&path) else {
            unreachable!("the fields are read");
        };
        let kinds: Vec<(&str, &FieldKind)> =
            fields.iter().map(|f| (f.name.as_str(), &f.kind)).collect();
        assert_eq!(
            kinds,
            [
                ("height", &FieldKind::Curve),
                ("fade", &FieldKind::Gradient),
                ("ground", &FieldKind::LayerMask),
                ("skin", &FieldKind::Asset("material".into())),
                ("body", &FieldKind::Asset("mesh".into())),
                ("label", &FieldKind::Asset("font".into())),
                ("brain", &FieldKind::Asset("animator".into())),
            ]
        );
        let ScriptValue::Curve(c) = &fields[0].default else {
            unreachable!("a curve");
        };
        assert_eq!(c.keys.len(), 3);
        assert!(c.smooth);
        assert_eq!(fields[2].default, ScriptValue::Number(5.0));
        // Set in the inspector: the instance sees that.
        let mut scene = Scene::new("t");
        let e = scene.spawn("Jumper", None);
        let mut slot = ScriptSlot::new(ScriptRef::new("jump"));
        slot.fields.push(umbara_scene::components::ScriptField {
            name: "height".into(),
            value: ScriptValue::Curve(Curve {
                keys: vec![
                    CurveKey {
                        time: 0.0,
                        value: 4.0,
                    },
                    CurveKey {
                        time: 1.0,
                        value: 4.0,
                    },
                ],
                smooth: false,
            }),
        });
        slot.fields.push(umbara_scene::components::ScriptField {
            name: "fade".into(),
            value: ScriptValue::Gradient(Gradient::between(Color::WHITE, Color::WHITE)),
        });
        scene.insert(e, Scripts { slots: vec![slot] });
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            texts(&mut rt),
            [
                "curve  4  4  2  false",
                "gradient  1  1  1  5",
                "made  2  1  0.5",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn declared_fields_carry_their_kind_and_options() {
        let dir = temp("declared");
        let path = write(
            &dir,
            "spawner.luau",
            r#"local S = {}
S.speed = Field(5, { header = "Movement", tooltip = "Units per second", group = "Motion", space = 8, separator = true, note = "How fast", image = "Textures/Speed.png", image_height = 40 })
S.turn = Range(90, 0, 360)
S.target = Entity("Rigidbody", "Car")
S.bullet = Prefab()
S.tint = Color(1, 0.5, 0)
S.mode = Enum("Walk", { "Walk", "Run" })
S.stops = List(Entity())
S.secret = Field(1, { hide = true })
return S
"#,
        );
        let fields = script_fields(&path);
        let Ok(fields) = fields else {
            unreachable!("{:?}", fields.err());
        };
        let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["speed", "turn", "target", "bullet", "tint", "mode", "stops"]
        );
        assert_eq!(fields[0].header.as_deref(), Some("Movement"));
        assert_eq!(fields[0].tooltip.as_deref(), Some("Units per second"));
        assert_eq!(fields[0].group.as_deref(), Some("Motion"));
        assert_eq!(
            fields[0].decor,
            FieldDecor {
                space: 8.0,
                separator: true,
                image: Some("Textures/Speed.png".into()),
                image_height: 40.0,
                note: Some("How fast".into()),
            }
        );
        assert_eq!(
            fields[1].group, None,
            "fields without one aren't in a group"
        );
        assert_eq!(fields[1].range, Some((0.0, 360.0)));
        assert_eq!(fields[1].default, ScriptValue::Number(90.0));
        assert_eq!(
            fields[2].kind,
            FieldKind::Entity(vec!["Rigidbody".into(), "Car".into()])
        );
        assert_eq!(fields[3].kind, FieldKind::Asset("prefab".into()));
        assert_eq!(
            fields[4].default,
            ScriptValue::Color(Color::rgb(1.0, 0.5, 0.0))
        );
        assert_eq!(
            fields[5].kind,
            FieldKind::Enum(vec!["Walk".into(), "Run".into()])
        );
        assert_eq!(
            fields[6].kind,
            FieldKind::List(Box::new(FieldKind::Entity(vec![])))
        );
    }

    struct WithPrefab {
        dir: PathBuf,
        spawner: PathBuf,
        mover: PathBuf,
        prefab: SceneData,
    }

    impl ScriptSource for WithPrefab {
        fn script(&self, guid: &str) -> Result<ScriptCode, String> {
            match guid {
                "spawner" => ScriptCode::read(&self.spawner, &self.dir),
                "mover" => ScriptCode::read(&self.mover, &self.dir),
                _ => Err(format!("no {guid}")),
            }
        }

        fn prefab(&self, guid: &str) -> Option<SceneData> {
            (guid == "bullet").then(|| self.prefab.clone())
        }
    }

    #[test]
    fn fields_point_at_entities_and_prefabs_scripts_can_instantiate() {
        let dir = temp("refs");
        let spawner = write(
            &dir,
            "spawner.luau",
            r#"local S = {}
S.target = Entity()
S.bullet = Prefab()
S.nothing = Entity()
S.stops = List(Entity())
function S:start()
    print(self.target.name, self.nothing == nil, #self.stops)
    Scene.instantiate(self.bullet, vector.create(1, 2, 3))
    Scene.load("Level 2")
end
return S
"#,
        );
        let mover = write(&dir, "mover.luau", MOVER);
        // The prefab: one entity moved by the mover script.
        let mut p = Scene::new("bullet");
        let b = p.spawn("Bullet", None);
        p.insert(
            b,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("mover"))],
            },
        );
        let source = WithPrefab {
            dir: dir.clone(),
            spawner,
            mover,
            prefab: p.to_data(),
        };
        let mut scene = Scene::new("t");
        let target = scene.spawn("Goal", None);
        let e = scene.spawn("Spawner", None);
        let mut slot = ScriptSlot::new(ScriptRef::new("spawner"));
        slot.set_field("target", ScriptValue::Entity(Some(scene.id(target))));
        slot.set_field("bullet", ScriptValue::Asset("bullet".into()));
        slot.set_field(
            "stops",
            ScriptValue::List(vec![ScriptValue::Entity(Some(scene.id(target)))]),
        );
        scene.insert(e, Scripts { slots: vec![slot] });
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.5, &Input::default());
        let logs = rt.take_logs();
        assert_eq!(
            logs.first().map(|l| l.text.as_str()),
            Some("Goal  true  1"),
            "{logs:?}"
        );
        let Some(bullet) = scene.find("Bullet") else {
            unreachable!("instantiated");
        };
        assert_eq!(
            transform_of(&scene, bullet).position,
            Vec3::new(1.0, 2.0, 3.0)
        );
        let asked: Vec<String> = rt
            .take_scene_requests()
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(asked, ["Level 2"]);
        // The bullet's own script runs from the next frame.
        rt.update(&mut scene, 0.5, &Input::default());
        assert!(transform_of(&scene, bullet).position.x > 1.5);
    }

    /// What Scene.instantiate makes has its scripts at once (set up by the caller the same
    /// frame, run once from the next), under the parent it's given.
    #[test]
    fn instantiated_scripts_are_there_the_same_frame() {
        let dir = temp("instantiate-now");
        let spawner = write(
            &dir,
            "spawner.luau",
            r#"local S = {}
S.bullet = Prefab()
function S:start()
    local b = Scene.instantiate(self.bullet, vector.create(1, 0, 0), nil, self.entity)
    local m = b:get_component("mover")
    print(m ~= nil, m and m.speed)
    m.speed = 10
end
return S
"#,
        );
        let mover = write(&dir, "mover.luau", MOVER);
        let mut p = Scene::new("bullet");
        let b = p.spawn("Bullet", None);
        p.insert(
            b,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("mover"))],
            },
        );
        let source = WithPrefab {
            dir: dir.clone(),
            spawner,
            mover,
            prefab: p.to_data(),
        };
        let mut scene = Scene::new("t");
        let e = scene.spawn("Spawner", None);
        let mut slot = ScriptSlot::new(ScriptRef::new("spawner"));
        slot.set_field("bullet", ScriptValue::Asset("bullet".into()));
        scene.insert(e, Scripts { slots: vec![slot] });
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.5, &Input::default());
        assert_eq!(texts(&mut rt).first().map(String::as_str), Some("true  2"));
        let Some(bullet) = scene.find("Bullet") else {
            unreachable!("instantiated");
        };
        assert_eq!(scene.parent(bullet), Some(e), "under its parent");
        assert_eq!(rt.instance_count(), 2, "its script made once");
        rt.update(&mut scene, 0.5, &Input::default());
        let x = transform_of(&scene, bullet).position.x;
        assert!((x - 6.0).abs() < 1e-3, "moved at the speed set: {x}");
        let starts = texts(&mut rt)
            .iter()
            .filter(|t| t.starts_with("start"))
            .count();
        assert_eq!(starts, 1);
    }

    /// Scripts see the screen's size and convert through the main camera (or another).
    #[test]
    fn scripts_convert_between_the_screen_and_the_world() {
        let (mut scene, _, mut rt) = probe(
            "camera",
            r#"local P = {}
function P:update()
    local _, d = Camera.screen_to_ray(400, 200)
    local s = Camera.world_to_screen(vector.create(0, 0, 0))
    local p = Camera.screen_to_world(600, 200, 10)
    print(Screen.width, Screen.height, math.round(d.z), math.round(s.x), math.round(s.y),
        math.round(s.z), math.round(p.x * 100) / 100, Camera.main().name,
        Camera.world_to_screen(vector.create(0, 0, 20)) == nil)
end
return P
"#,
        );
        let cam = scene.spawn("Main", None);
        scene.set_transform(
            cam,
            umbara_scene::components::Transform {
                position: Vec3::new(0.0, 0.0, 10.0),
                ..Default::default()
            },
        );
        scene.insert(cam, umbara_scene::components::Camera::default());
        let input = Input {
            screen: [800.0, 400.0],
            ..Default::default()
        };
        rt.update(&mut scene, 0.1, &input);
        // 200 points right of the middle, 10 in front: as far right as tan(30°)·10·2/2.
        let x = (30f32.to_radians().tan() * 10.0 * 2.0 * 200.0 / 400.0 * 100.0).round() / 100.0;
        assert_eq!(
            texts(&mut rt),
            vec![format!("800  400  -1  400  200  10  {x}  Main  true")]
        );
    }

    /// A scene with one entity running `code` (as "Probe.luau"), and its runtime.
    fn probe(tag: &str, code: &str) -> (Scene, Entity, Runtime) {
        let dir = temp(tag);
        let path = write(&dir, "Probe.luau", code);
        let mut scene = Scene::new("t");
        let e = scene.spawn("Box", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("probe"))],
            },
        );
        let source = move |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        (scene, e, rt)
    }

    fn texts(rt: &mut Runtime) -> Vec<String> {
        rt.take_logs().into_iter().map(|l| l.text).collect()
    }

    /// A dropdown's options are read as a list of texts and set as a whole (a resolution
    /// menu filled while the game runs).
    #[test]
    fn dropdown_options_are_read_and_set() {
        let (mut scene, e, mut rt) = probe(
            "dropdown",
            r#"local P = {}
function P:start()
    local d = self.entity:get_component("UI Dropdown")
    print(#d.options, d.options[1])
    d.options = { "1280 x 720", "1920 x 1080", 2560 }
    print(#d.options, d.options[3])
end
return P
"#,
        );
        scene.insert(
            e,
            umbara_scene::components::UiDropdown {
                options: vec!["Low".into(), "High".into()],
                ..Default::default()
            },
        );
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(texts(&mut rt), ["2  Low", "3  2560"]);
        assert_eq!(
            scene
                .get::<umbara_scene::components::UiDropdown>(e)
                .map(|d| d.options),
            Some(vec![
                "1280 x 720".into(),
                "1920 x 1080".into(),
                "2560".into()
            ])
        );
    }

    /// Buttons, toggles, sliders and dropdowns made from a script, as the editor makes them
    /// (a button's label, a toggle's), their functions called when they're used.
    #[test]
    fn scripts_make_controls_that_call_back() {
        let (mut scene, _, mut rt) = probe(
            "controls",
            r#"local P = {}
function P:start()
    local canvas = UI.canvas()
    UI.button(canvas, { name = "Play", text = "Play", on_click = function() print("clicked") end })
    UI.toggle(canvas, { name = "Vsync", text = "VSync", is_on = true,
        on_value_changed = function(on) print("toggled", on) end })
    UI.slider(canvas, { name = "Volume", min = 0, max = 10, value = 4,
        on_value_changed = function(v) print("slid", v) end })
    UI.dropdown(canvas, { name = "Quality", options = { "Low", "High" }, value = 2,
        on_value_changed = function(i) print("chose", i) end })
    local ok, err = pcall(UI.button, canvas, { on_click = 3 })
    print(ok)
end
return P
"#,
        );
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(texts(&mut rt), ["false"], "on_click must be a function");
        let find = |n: &str| scene.find(n).map(|e| scene.id(e));
        let (Some(play), Some(vsync), Some(volume), Some(quality)) =
            (find("Play"), find("Vsync"), find("Volume"), find("Quality"))
        else {
            unreachable!("made")
        };
        let label = scene
            .entity(play)
            .and_then(|e| scene.children(e).first().copied())
            .and_then(|l| scene.get::<umbara_scene::components::UiText>(l));
        assert_eq!(label.map(|t| t.text), Some("Play".to_owned()));
        assert_eq!(
            scene
                .entity(volume)
                .and_then(|e| scene.get::<umbara_scene::components::UiSlider>(e))
                .map(|s| (s.min, s.max, s.value)),
            Some((0.0, 10.0, 4.0))
        );
        assert_eq!(
            scene
                .entity(quality)
                .and_then(|e| scene.get::<umbara_scene::components::UiDropdown>(e))
                .map(|d| (d.options.len(), d.value)),
            Some((2, 2))
        );
        rt.ui_event(play, "on_click", UiArg::None);
        rt.ui_event(vsync, "on_value_changed", UiArg::Bool(false));
        rt.ui_event(volume, "on_value_changed", UiArg::Number(7.0));
        rt.ui_event(quality, "on_value_changed", UiArg::Number(1.0));
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            texts(&mut rt),
            ["clicked", "toggled  false", "slid  7", "chose  1"]
        );
    }

    /// Scripts read and change the scene's own lighting: its fog, sky, ambient light; what
    /// it doesn't have, or can't take, is an error.
    #[test]
    fn scripts_read_and_change_the_scenes_lighting() {
        let (mut scene, _, mut rt) = probe(
            "lighting",
            r#"local P = {}
function P:start()
    print(Lighting.fog, Lighting.sky, Lighting.fog_density)
    Lighting.fog = false
    Lighting.sky = "Gradient"
    Lighting.fog_density = 0.05
    Lighting.ambient_color = Color(0.2, 0.4, 0.6)
    print(pcall(function() Lighting.weather = 1 end))
    print(pcall(function() Lighting.sky = "Stormy" end))
end
return P
"#,
        );
        scene.settings.lighting.fog = true;
        let density = scene.settings.lighting.fog_density;
        rt.update(&mut scene, 0.1, &Input::default());
        let logs = texts(&mut rt);
        assert_eq!(logs[0], format!("true  Procedural  {}", f64::from(density)));
        assert!(
            logs[1].starts_with("false") && logs[2].starts_with("false"),
            "{logs:?}"
        );
        let l = &scene.settings.lighting;
        assert!(!l.fog);
        assert_eq!(l.sky, umbara_scene::settings::SkyMode::Gradient);
        assert_eq!(l.fog_density, 0.05);
        assert!((l.ambient_color.g - 0.4).abs() < 1e-6);
    }

    /// Scripts turn the scene's realtime GI off and on (a cinematic leaving a lit hall for
    /// space); anything but a checkbox's value is an error.
    #[test]
    fn scripts_switch_the_scenes_realtime_gi() {
        let (mut scene, _, mut rt) = probe(
            "gi",
            r#"local P = {}
function P:start()
    print(Lighting.realtime_gi)
    Lighting.realtime_gi = false
    print(Lighting.realtime_gi)
    print(pcall(function() Lighting.realtime_gi = 1 end))
end
return P
"#,
        );
        scene.settings.realtime_gi.enabled = true;
        rt.update(&mut scene, 0.1, &Input::default());
        let logs = texts(&mut rt);
        assert_eq!(logs.first().map(String::as_str), Some("true"), "{logs:?}");
        assert_eq!(logs.get(1).map(String::as_str), Some("false"), "{logs:?}");
        assert!(
            logs.get(2).is_some_and(|l| l.starts_with("false")),
            "{logs:?}"
        );
        assert!(!scene.settings.realtime_gi.enabled);
    }

    #[test]
    fn the_lifecycle_runs_in_order() {
        let (mut scene, e, mut rt) = probe(
            "lifecycle",
            r#"local P = {}
function P:init() print("init") end
function P:on_enable() print("enable") end
function P:start() print("start") end
function P:physics_update(dt) print("fixed") end
function P:update(dt) print("update") end
function P:post_update(dt) print("late") end
function P:on_disable() print("disable") end
function P:on_destroy() print("destroy") end
return P
"#,
        );
        rt.update(&mut scene, 0.021, &Input::default());
        assert_eq!(
            texts(&mut rt),
            ["init", "enable", "start", "fixed", "update", "late"]
        );
        // A long frame runs several fixed steps.
        rt.update(&mut scene, 0.061, &Input::default());
        assert_eq!(
            texts(&mut rt),
            ["fixed", "fixed", "fixed", "update", "late"]
        );
        // Switched off: on_disable, and nothing more.
        scene.set_active(e, false);
        rt.update(&mut scene, 0.01, &Input::default());
        assert_eq!(texts(&mut rt), ["disable"]);
        scene.set_active(e, true);
        rt.update(&mut scene, 0.0, &Input::default());
        assert_eq!(texts(&mut rt), ["enable", "update", "late"]);
    }

    #[test]
    fn destroy_happens_at_the_end_of_the_frame_after_on_destroy() {
        let (mut scene, e, mut rt) = probe(
            "destroy",
            r#"local P = {}
function P:update(dt)
    if Time.frame == 1 then
        self.entity:destroy()
        print("still here", self.entity.exists)
    end
end
function P:on_destroy() print("bye") end
return P
"#,
        );
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(texts(&mut rt), ["still here  true", "bye"]);
        assert!(!scene.contains(e));
        assert_eq!(rt.instance_count(), 0);
    }

    #[test]
    fn coroutines_wait_seconds_and_frames_and_invoke_calls_later() {
        let (mut scene, _, mut rt) = probe(
            "coroutines",
            r#"local P = {}
function P:start()
    self:start_coroutine(function()
        print("begin")
        wait(1)
        print("after a second")
        wait_frames(2)
        print("two frames later")
    end)
    self:invoke("ping", 0.5)
end
function P:ping() print("ping") end
return P
"#,
        );
        let mut all = Vec::new();
        for _ in 0..8 {
            rt.update(&mut scene, 0.3, &Input::default());
            all.push(texts(&mut rt).join(","));
        }
        assert_eq!(
            all,
            // At 0.3, 0.6, 0.9…: the wait ends at 1.3, the invoke at 0.8.
            [
                "begin",
                "",
                "ping",
                "",
                "after a second",
                "",
                "two frames later",
                ""
            ]
        );
    }

    #[test]
    fn time_scale_slows_the_game() {
        let (mut scene, _, mut rt) = probe(
            "timescale",
            r#"local P = {}
function P:start() Time.time_scale = 0.5 end
function P:update(dt) print(dt, Time.unscaled_dt) end
return P
"#,
        );
        rt.update(&mut scene, 0.25, &Input::default());
        rt.update(&mut scene, 0.25, &Input::default());
        let logs = texts(&mut rt);
        assert_eq!(logs[0], "0.25  0.25");
        assert_eq!(logs[1], "0.125  0.25");
    }

    /// A script's local named as an engine global is found (with its line), whatever the
    /// form of its declaration; comments, strings and other names aren't.
    #[test]
    fn locals_hiding_engine_globals_are_found() {
        let src = r#"--!strict
local Field = GameScript()
Field.speed = Field(3)
local a, Input = 1, 2
local function Color() end
-- local Time = 1
print("local Scene")
--[[
local Audio = 1
]]
local Fields, Inputs = 1, 2
return Field
"#;
        let found = shadowed_globals(src);
        assert_eq!(
            found,
            [
                (2, "Field".to_owned()),
                (4, "Input".to_owned()),
                (5, "Color".to_owned())
            ]
        );
        assert!(engine_globals().contains(&"GameScript"));
    }

    #[test]
    fn entities_and_components_through_the_api() {
        let (mut scene, e, mut rt) = probe(
            "entity",
            r#"local P = {}
P.speed = 3
function P:start()
    local child = Scene.spawn("Child", "cube")
    child.parent = self.entity
    print(#self.entity.children, child.parent.name)
    local mr = child:get_component("MeshRenderer")
    mr.color = vector.create(1, 0, 0)
    -- The same as child.renderer: its material's properties too, by either name.
    mr:set_color("emission", vector.create(0, 1, 0))
    print(child:get_component("Mesh Renderer"):get_property("emission") == vector.create(0, 1, 0), child:get_component("RigidBody"))
    local light = child:add_component("Light")
    light.intensity = 2.5
    print(light.intensity, light.kind)
    print(self.entity:get_component("Probe").speed, self.enabled)
    local hand = Scene.spawn("Hand")
    hand.parent = child
    local gun = Scene.spawn("Gun")
    gun.parent = hand
    print(self.entity:find("Child/Hand/Gun") == gun, self.entity:find("Child/Foot"), self.entity:find_descendant("Gun") == gun, child:find_descendant("Child"))
end
return P
"#,
        );
        rt.update(&mut scene, 0.1, &Input::default());
        let logs = texts(&mut rt);
        assert_eq!(
            logs,
            [
                "1  Box",
                "true  nil",
                "2.5  Directional",
                "3  true",
                "true  nil  true  nil"
            ],
            "{logs:?}"
        );
        let child = scene.children(e)[0];
        assert_eq!(scene.get::<Light>(child).map(|l| l.intensity), Some(2.5));
        assert_eq!(
            scene.get::<MeshRenderer>(child).map(|m| m.color),
            Some(Color::rgb(1.0, 0.0, 0.0))
        );
    }

    /// An interface colour reads as a vector; its opacity is `alpha` (`<name>_alpha` for a
    /// colour called `<name>_color`); setting the colour keeps it.
    #[test]
    fn interface_colours_and_their_opacity() {
        let (mut scene, e, mut rt) = probe(
            "fade",
            r#"local P = {}
function P:start()
    local img = self.entity:add_component("UiImage")
    img.color = vector.create(1, 0, 0)
    img.alpha = 0.25
    local fx = self.entity:add_component("UiEffects")
    fx.shadow_alpha = 0.75
    print(img.alpha, img.color.x, fx.shadow_alpha)
    -- A line's fill: its colour's opacity by either name.
    local line = self.entity:add_component("UiLine")
    line.fill_color_alpha = 0.5
    print(line.fill_alpha, line.fill_color_alpha)
end
return P
"#,
        );
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(texts(&mut rt), ["0.25  1  0.75", "0.5  0.5"]);
        let c = scene
            .get::<umbara_scene::components::UiImage>(e)
            .map(|i| i.color);
        assert_eq!(
            c,
            Some(umbara_scene::components::Rgba::new(1.0, 0.0, 0.0, 0.25))
        );
    }

    /// The functions a UI element's events name in the Inspector run after its own scripts
    /// hear the event: on another entity's scripts (or its own), with the event's value or
    /// a set one; a script's functions are listed for the Inspector.
    #[test]
    fn interface_events_call_the_functions_set_for_them() {
        use umbara_scene::components::{EventArgument, EventCall, UiButton, UiSlider};
        let dir = temp("event-calls");
        let door = write(
            &dir,
            "Door.luau",
            r#"local D = {}
function D:start() end
function D:open(how) print("open", self.entity.name, how) end
function D._hidden() end
function D:close() print("close") end
return D
"#,
        );
        let mut scene = Scene::new("t");
        let button = scene.spawn("Button", None);
        let gate = scene.spawn("Gate", None);
        scene.insert(
            gate,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("door"))],
            },
        );
        let gate_id = scene.id(gate);
        let call = |function: &str, argument: EventArgument| EventCall {
            target: gate_id,
            function: function.into(),
            argument,
            number_value: 2.5,
            text_value: "slowly".into(),
            ..Default::default()
        };
        scene.insert(
            button,
            UiButton {
                on_click: vec![
                    call("open", EventArgument::Text),
                    call("missing", EventArgument::None),
                    call("close", EventArgument::None),
                ],
                ..Default::default()
            },
        );
        scene.insert(
            button,
            UiSlider {
                on_value_changed: vec![call("open", EventArgument::EventValue)],
                ..Default::default()
            },
        );
        let path = door.clone();
        let source = move |_: &str| ScriptCode::read(&path, &dir);
        let Ok(mut rt) = Runtime::new(&scene, &source) else {
            unreachable!()
        };
        rt.update(&mut scene, 0.1, &Input::default());
        let id = scene.id(button);
        rt.click(id);
        rt.ui_event(id, "on_value_changed", UiArg::Number(0.75));
        rt.update(&mut scene, 0.1, &Input::default());
        assert_eq!(
            texts(&mut rt),
            ["open  Gate  slowly", "close", "open  Gate  0.75"]
        );
        assert_eq!(
            script_functions(&door),
            Ok(vec!["open".into(), "close".into()])
        );
    }

    /// Scripts whose slots name WebAssembly modules (their code, as WAT text), on entities
    /// by name.
    fn wasm_runtime(scene: &Scene, modules: &[(&'static str, &'static str)]) -> Runtime {
        let codes: HashMap<String, Vec<u8>> = modules
            .iter()
            .map(|(guid, wat)| {
                let code = wat::parse_str(wat);
                let Ok(code) = code else {
                    unreachable!("{guid}: {:?}", code.err());
                };
                ((*guid).to_owned(), code)
            })
            .collect();
        let source = move |guid: &str| {
            codes
                .get(guid)
                .map(|code| ScriptCode {
                    name: format!("{guid}.wasm"),
                    code: code.clone(),
                    file: None,
                })
                .ok_or_else(|| guid.to_owned())
        };
        let rt = Runtime::new(scene, &source);
        let Ok(rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt
    }

    /// A WebAssembly module runs as a script: `start` logs, `update` moves its entity up by
    /// `dt` times its light's intensity (read through `get_value`), a key sets the light's
    /// intensity, `on_destroy` logs; it finds other entities by name.
    #[test]
    fn webassembly_modules_run_as_scripts() {
        use umbara_scene::components::Light;
        const MOVER: &str = r#"(module
  (import "umbara" "log" (func $log (param i32 i32 i32)))
  (import "umbara" "get_vec3" (func $get (param i64 i32 i32) (result i32)))
  (import "umbara" "set_vec3" (func $set (param i64 i32 f32 f32 f32) (result i32)))
  (import "umbara" "get_value" (func $value (param i64 i32 i32 i32) (result i32)))
  (import "umbara" "set_value" (func $set_value (param i64 i32 i32 f32 f32 f32) (result i32)))
  (import "umbara" "find" (func $find (param i32 i32) (result i64)))
  (import "umbara" "key" (func $key (param i32 i32 i32) (result i32)))
  (import "umbara" "destroy" (func $destroy (param i64) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "started")
  (data (i32.const 16) "Light.intensity")
  (data (i32.const 32) "Lamp")
  (data (i32.const 40) "space")
  (data (i32.const 46) "x")
  (data (i32.const 48) "gone")
  (data (i32.const 56) "found")
  (func (export "start")
    (call $log (i32.const 0) (i32.const 0) (i32.const 7))
    (if (i64.ne (call $find (i32.const 32) (i32.const 4)) (i64.const 0))
      (then (call $log (i32.const 0) (i32.const 56) (i32.const 5)))))
  (func (export "update") (param $dt f32)
    (drop (call $get (i64.const 0) (i32.const 0) (i32.const 64)))
    (drop (call $value (i64.const 0) (i32.const 16) (i32.const 15) (i32.const 80)))
    (drop (call $set (i64.const 0) (i32.const 0)
      (f32.load (i32.const 64))
      (f32.add (f32.load (i32.const 68))
        (f32.mul (local.get $dt) (f32.load (i32.const 80))))
      (f32.load (i32.const 72))))
    (if (call $key (i32.const 40) (i32.const 5) (i32.const 1))
      (then
        (drop (call $set_value (i64.const 0) (i32.const 16) (i32.const 15)
          (f32.const 5) (f32.const 0) (f32.const 0)))))
    (if (call $key (i32.const 46) (i32.const 1) (i32.const 1))
      (then (drop (call $destroy (i64.const 0))))))
  (func (export "on_destroy")
    (call $log (i32.const 1) (i32.const 48) (i32.const 4))))"#;
        let mut scene = Scene::new("t");
        let e = scene.spawn("Mover", None);
        scene.insert(
            e,
            Light {
                intensity: 2.0,
                ..Default::default()
            },
        );
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("mover"))],
            },
        );
        scene.spawn("Lamp", None);
        let mut rt = wasm_runtime(&scene, &[("mover", MOVER)]);
        assert_eq!(rt.instance_count(), 1);
        for _ in 0..2 {
            rt.update(&mut scene, 0.5, &Input::default());
        }
        assert_eq!(texts(&mut rt), ["started", "found"]);
        let y = |scene: &Scene| scene.get::<Transform>(e).map(|t| t.position.y);
        // Two frames of half a second at an intensity of 2.
        assert_eq!(y(&scene), Some(2.0));
        let mut space = Input::default();
        space.pressed.insert("space".to_owned());
        space.down.insert("space".to_owned());
        rt.update(&mut scene, 0.5, &space);
        assert_eq!(scene.get::<Light>(e).map(|l| l.intensity), Some(5.0));
        // X: destroyed (at the frame's end), its on_destroy heard.
        let id = scene.id(e);
        let mut x = Input::default();
        x.pressed.insert("x".to_owned());
        x.down.insert("x".to_owned());
        rt.update(&mut scene, 0.5, &x);
        assert!(scene.entity(id).is_none(), "destroyed");
        let logs = rt.take_logs();
        assert!(
            logs.iter()
                .any(|l| l.level == Level::Warning && l.text == "gone"),
            "{logs:?}"
        );
        assert_eq!(rt.instance_count(), 0);
    }

    /// A script stuck in a loop is stopped once its budget runs out (the clock read only now
    /// and then), with an error, and the other scripts go on.
    #[test]
    fn endless_scripts_stop() {
        let dir = temp("endless");
        write(
            &dir,
            "Spin.luau",
            "local S = GameScript()\nfunction S:update()\n    local n = 0\n    while true do\n        n += 1\n    end\nend\nreturn S\n",
        );
        write(
            &dir,
            "Tick.luau",
            "local T = GameScript()\nfunction T:update()\n    Log.info(\"tick\", Time.frame)\nend\nreturn T\n",
        );
        let source = {
            let dir = dir.clone();
            move |guid: &str| ScriptCode::read(&dir.join(format!("{guid}.luau")), &dir)
        };
        let mut scene = Scene::new("t");
        for name in ["Spin", "Tick"] {
            let e = scene.spawn(name, None);
            scene.insert(
                e,
                Scripts {
                    slots: vec![ScriptSlot::new(ScriptRef::new(name))],
                },
            );
        }
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let started = Instant::now();
        rt.update(&mut scene, 0.1, &Input::default());
        rt.update(&mut scene, 0.1, &Input::default());
        assert!(started.elapsed() < BUDGET * 2, "stopped in its budget");
        let logs = rt.take_logs();
        let errors: Vec<&str> = logs
            .iter()
            .filter(|l| l.level == Level::Error)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(errors.len(), 1, "reported once: {errors:?}");
        assert!(errors[0].contains("ran too long"), "{errors:?}");
        let ticks = logs.iter().filter(|l| l.text.starts_with("tick")).count();
        assert_eq!(ticks, 2, "the others go on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A loop round a pcall'd endless loop stops too: the pcall catches the error, but it's
    /// raised again at once (it was raised again only 256 interrupts later, inside the pcall
    /// once more, and the frame never ended). The Inspector's reading of a script with an
    /// endless loop at its top stops as well.
    #[test]
    fn pcall_doesnt_keep_endless_loops_going() {
        let dir = temp("endless_pcall");
        let path = write(
            &dir,
            "Stubborn.luau",
            "local S = GameScript()\nfunction S:update()\n    while true do\n        pcall(function() while true do end end)\n    end\nend\nreturn S\n",
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Stubborn", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("s"))],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        let started = Instant::now();
        rt.update(&mut scene, 0.1, &Input::default());
        assert!(started.elapsed() < BUDGET * 2, "stopped in its budget");
        let logs = rt.take_logs();
        assert!(
            logs.iter()
                .any(|l| l.level == Level::Error && l.text.contains("ran too long")),
            "{logs:?}"
        );
        let top = write(
            &dir,
            "Top.luau",
            "local T = GameScript()\nT.speed = 1\nwhile true do end\nreturn T\n",
        );
        let started = Instant::now();
        let read = script_fields(&top);
        // About the budget; far more allowed, for a machine busy with other work (without
        // the watchdog it never ends).
        assert!(started.elapsed() < READ_BUDGET * 10);
        assert!(read.is_err_and(|e| e.contains("too long")));
        assert!(script_functions(&top).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A module that never ends a call is stopped, with an error, and the game goes on; one
    /// importing what the engine doesn't have doesn't load.
    #[test]
    fn endless_webassembly_modules_stop() {
        const LOOP: &str = r#"(module
  (func (export "update") (param f32) (loop $l (br $l))))"#;
        let mut scene = Scene::new("t");
        let e = scene.spawn("Spinner", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("loop"))],
            },
        );
        let mut rt = wasm_runtime(&scene, &[("loop", LOOP)]);
        rt.update(&mut scene, 0.1, &Input::default());
        rt.update(&mut scene, 0.1, &Input::default());
        let errors: Vec<String> = rt
            .take_logs()
            .into_iter()
            .filter(|l| l.level == Level::Error)
            .map(|l| l.text)
            .collect();
        assert_eq!(errors.len(), 1, "reported once: {errors:?}");
        assert!(errors[0].contains("ran too long"), "{errors:?}");
        let bad = wat::parse_str(r#"(module (import "umbara" "teleport" (func (param f32))))"#);
        let Ok(bad) = bad else {
            unreachable!();
        };
        let checked = wasm::check(&bad, "Bad.wasm");
        assert!(
            checked
                .as_ref()
                .is_err_and(|e| e.contains("umbara.teleport")),
            "{checked:?}"
        );
        assert!(compile(&bad, "Bad.wasm").is_err());
        let Ok(good) = wat::parse_str(LOOP) else {
            unreachable!();
        };
        assert_eq!(compile(&good, "Loop.wasm"), Ok(good.clone()));
    }

    #[test]
    fn tags_and_layers_through_the_api() {
        let (mut scene, e, mut rt) = probe(
            "tags",
            r#"local P = GameScript()
function P:start()
    self.entity.tag = "Player"
    self.entity.layer = Layers.index("Water")
    local other = Scene.spawn("Other")
    other.tag = "Player"
    print(self.entity.tag, self.entity.layer, self.entity:compare_tag("Player"))
    print(#Scene.find_all_with_tag("Player"), Scene.find_with_tag("Player").name)
    print(Layers.name(0), Layers.name(9), Layers.index("Enemies"), Layers.mask("Default", "Water"))
    print(pcall(function() self.entity.layer = 40 end))
end
return P
"#,
        );
        let mut layers = umbara_scene::tags::TagsAndLayers::default().layers;
        layers[9] = "Enemies".into();
        rt.set_layers(&layers);
        rt.update(&mut scene, 0.1, &Input::default());
        let logs = texts(&mut rt);
        assert_eq!(logs[0], "Player  4  true", "{logs:?}");
        assert_eq!(logs[1], "2  Box", "{logs:?}");
        assert_eq!(logs[2], "Default  Enemies  9  17", "{logs:?}");
        assert!(logs[3].starts_with("false"), "{logs:?}");
        assert_eq!((scene.tag(e), scene.layer(e)), ("Player".to_owned(), 4));
    }

    #[test]
    fn scripts_added_by_add_component_run_from_the_next_frame() {
        let dir = temp("add");
        let probe = write(
            &dir,
            "Probe.luau",
            "local P = {}\nfunction P:start() self.entity:add_component(\"Mover\") end\nreturn P\n",
        );
        let mover = write(&dir, "Mover.luau", MOVER);
        let mut scene = Scene::new("t");
        let e = scene.spawn("Box", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("probe"))],
            },
        );
        // The mover is in the scene (switched off elsewhere), so its class is known.
        let other = scene.spawn("Other", None);
        let mut off = ScriptSlot::new(ScriptRef::new("mover"));
        off.enabled = false;
        scene.insert(other, Scripts { slots: vec![off] });
        let source = |g: &str| match g {
            "probe" => ScriptCode::read(&probe, &dir),
            _ => ScriptCode::read(&mover, &dir),
        };
        let Ok(mut rt) = Runtime::new(&scene, &source) else {
            unreachable!()
        };
        rt.update(&mut scene, 0.5, &Input::default());
        assert_eq!(scene.get::<Scripts>(e).map(|s| s.slots.len()), Some(2));
        rt.update(&mut scene, 0.5, &Input::default());
        assert!(
            transform_of(&scene, e).position.x > 0.9,
            "the mover moved it"
        );
    }

    /// A script no entity of the scene has is added by name all the same: the game's
    /// scripts are known (compiled, run the first time one is added).
    #[test]
    fn scripts_the_scene_doesnt_have_are_added_by_name() {
        struct Source {
            dir: std::path::PathBuf,
            probe: std::path::PathBuf,
            mover: std::path::PathBuf,
        }
        impl ScriptSource for Source {
            fn script(&self, guid: &str) -> Result<ScriptCode, String> {
                match guid {
                    "probe" => ScriptCode::read(&self.probe, &self.dir),
                    "mover" => ScriptCode::read(&self.mover, &self.dir),
                    _ => Err(format!("no script {guid}")),
                }
            }
            fn scripts(&self) -> Vec<(String, ScriptCode)> {
                ["probe", "mover"]
                    .into_iter()
                    .filter_map(|g| Some((g.to_owned(), self.script(g).ok()?)))
                    .collect()
            }
        }
        let dir = temp("add-unused");
        let probe = write(
            &dir,
            "Probe.luau",
            "local P = {}
function P:start() self.entity:add_component(\"Mover\") end
return P
",
        );
        let mover = write(&dir, "Mover.luau", MOVER);
        let mut scene = Scene::new("t");
        let e = scene.spawn("Box", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("probe"))],
            },
        );
        let source = Source { dir, probe, mover };
        let Ok(mut rt) = Runtime::new(&scene, &source) else {
            unreachable!()
        };
        rt.update(&mut scene, 0.5, &Input::default());
        let errors: Vec<String> = rt
            .take_logs()
            .into_iter()
            .filter(|l| l.level == Level::Error)
            .map(|l| l.text)
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            scene.get::<Scripts>(e).map(|s| s
                .slots
                .iter()
                .map(|x| x.script.guid().to_owned())
                .collect::<Vec<_>>()),
            Some(vec!["probe".to_owned(), "mover".to_owned()])
        );
        rt.update(&mut scene, 0.5, &Input::default());
        assert!(
            transform_of(&scene, e).position.x > 0.9,
            "the mover moved it"
        );
    }

    #[test]
    fn scripts_read_actions_and_get_callbacks() {
        let (mut scene, _, mut rt) = probe(
            "actions",
            r#"local P = {}
function P:start()
    Input.on("Jump", function(value, ctx) print("jumped", value, ctx.player) end)
    self:on_input("Fire", function(self, value) print("fire from", self.entity.name) end, "started")
end
function P:update(dt)
    local move = Input.read("Move")
    print(move.x, move.y, Input.pressed("Jump"), Input.held("Sprint"), Input.scheme())
end
return P
"#,
        );
        let mut input = Input::default();
        input.down.insert("d".into());
        input.down.insert("space".into());
        input.down.insert("shift".into());
        input.pressed.insert("space".into());
        input.buttons[0] = true;
        // The first frame starts the script; its callbacks see the next one's input.
        rt.update(&mut scene, 0.1, &Input::default());
        let _ = texts(&mut rt);
        rt.update(&mut scene, 0.1, &input);
        assert_eq!(
            texts(&mut rt),
            [
                "jumped  1  1",
                "fire from  Box",
                "1  0  true  true  Keyboard&Mouse"
            ]
        );
    }

    #[test]
    fn scripts_switch_maps_and_rebind() {
        let (mut scene, _, mut rt) = probe(
            "rebind",
            r#"local P = {}
function P:start()
    Input.switch_map("UI")
    print(Input.map_enabled("Gameplay"), Input.binding_name("Submit"))
    Input.rebind("Submit", 1, "<Keyboard>/f")
    Input.start_rebind("Cancel", 1, function(path) print("rebound", path) end)
end
function P:update(dt)
    if Input.pressed("Submit") then print("submit") end
end
return P
"#,
        );
        let mut press = Input::default();
        press.down.insert("f".into());
        press.pressed.insert("q".into());
        rt.update(&mut scene, 0.1, &Input::default());
        rt.update(&mut scene, 0.1, &press);
        rt.update(&mut scene, 0.1, &press);
        let logs = texts(&mut rt);
        assert_eq!(logs[0], "false  Enter");
        assert!(logs.contains(&"submit".to_owned()), "{logs:?}");
        assert!(
            logs.contains(&"rebound  <Keyboard>/q".to_owned()),
            "{logs:?}"
        );
        assert!(rt.take_bindings_changed());
        assert_eq!(
            rt.binding_overrides()
                .get("UI/Submit#0")
                .map(String::as_str),
            Some("<Keyboard>/f")
        );
    }

    #[test]
    fn the_type_definitions_cover_the_api() {
        for name in [
            "declare Time",
            "declare Input",
            "declare Log",
            "declare Scene",
            "wait(",
            "wait_frames(",
            "Entity(...: string)",
            "Prefab()",
            "Range(",
            "GameScript(): GameScript",
            "[string]: any",
            "start_coroutine",
            "get_component",
            "switch_map",
            "start_rebind",
            "on_input",
            "instantiate",
            "declare Audio",
            "declare extern type AnimationPlayer",
            "declare extern type AnimatorPlayer",
            "AudioClip()",
            "play_one_shot",
        ] {
            assert!(DEFINITIONS.contains(name), "{name}");
        }
    }

    #[test]
    fn syntax_errors_show_when_compiling() {
        let e = compile(b"local x = = 1", "Scripts/Bad.luau");
        assert!(e.is_err_and(|e| e.contains("Scripts/Bad.luau")));
    }

    #[test]
    fn scripts_cannot_touch_files() {
        let dir = temp("sandbox");
        let path = write(
            &dir,
            "s.luau",
            "return { io = io ~= nil, os_exec = os and os.execute ~= nil }",
        );
        let fields = script_fields(&path);
        let Ok(fields) = fields else {
            unreachable!("{:?}", fields.err());
        };
        let value = |n: &str| {
            fields
                .iter()
                .find(|f| f.name == n)
                .map(|f| f.default.clone())
        };
        assert_eq!(value("io"), Some(ScriptValue::Bool(false)));
        assert_eq!(value("os_exec"), Some(ScriptValue::Bool(false)));
    }

    /// Scripts drive particle systems: a spark entity made, its system set up, a burst
    /// emitted, how many are alive read; they run with the game (and die out).
    #[test]
    fn scripts_emit_particles() {
        let (mut scene, _, mut rt) = probe(
            "particles",
            r#"local P = GameScript()
function P:start()
    local s = Scene.spawn("Sparks")
    local ps = s:add_component("Particle System")
    ps.rate = 0
    ps.lifetime_min = 0.2
    ps.lifetime_max = 0.2
    self.sparks = s
    s.particles:emit(12)
    print(s.particles.count, s.particles.rate, s.particles.is_playing)
end
function P:update(dt)
    if Time.frame == 3 then
        print(self.sparks.particles.count)
    end
end
return P
"#,
        );
        for _ in 0..3 {
            rt.update(&mut scene, 0.1, &Input::default());
        }
        let logs = texts(&mut rt);
        assert_eq!(logs, ["12  0  false", "0"], "{logs:?}");
    }

    /// Particles emitted with a transform ("at that transform"): its position read through it
    /// (it read the scene while the scene was borrowed to emit: a panic).
    #[test]
    fn particles_emit_at_a_transform() {
        use umbara_scene::particles::{ParticleSystem, Particles};
        let (mut scene, e, mut rt) = probe(
            "particles-at",
            r#"--!strict
local P = GameScript()
function P:start()
    self.transform.position = vector.create(5, 0, 0)
    self.particles:emit(2, self.transform :: any)
end
return P
"#,
        );
        scene.insert(
            e,
            ParticleSystem {
                rate: 0.0,
                play_on_start: false,
                ..Default::default()
            },
        );
        rt.update(&mut scene, 0.1, &Input::default());
        assert!(rt.take_logs().is_empty());
        let Some(st) = scene.get::<Particles>(e) else {
            unreachable!("the system ran");
        };
        assert_eq!(st.emissions.len(), 1);
        assert_eq!(
            st.emissions[0].params.position,
            Some(Vec3::new(5.0, 0.0, 0.0))
        );
    }

    /// Systems paused and resumed, particles emitted with what they start with, and the
    /// system's scripts told when it's done.
    #[test]
    fn scripts_pause_particles_emit_them_with_parameters_and_hear_them_stop() {
        use umbara_scene::particles::{ParticleSystem, Particles};
        let (mut scene, e, mut rt) = probe(
            "particles-more",
            r#"--!strict
local P = GameScript()
function P:start()
    local ps = self.particles
    ps:emit(4, { position = vector.create(1, 2, 3), velocity = vector.zero, color = Color(1, 0, 0), alpha = 0.5, size = 2, lifetime = 0.25 })
    ps:pause()
    Log.info("paused", ps.is_paused, ps.count, ps.is_alive)
end
function P:update()
    if Time.frame == 3 then
        self.particles:resume()
        Log.info("resumed", self.particles.is_paused, self.particles.count)
    end
end
function P:on_particle_system_stopped()
    Log.info("stopped", Time.frame, self.particles.count)
end
return P
"#,
        );
        scene.insert(
            e,
            ParticleSystem {
                rate: 0.0,
                play_on_start: false,
                ..Default::default()
            },
        );
        for _ in 0..8 {
            rt.update(&mut scene, 0.1, &Input::default());
        }
        let Some(st) = scene.get::<Particles>(e) else {
            unreachable!("the system ran");
        };
        assert_eq!(st.emissions.len(), 1);
        let em = st.emissions[0];
        assert_eq!((em.first, em.count), (0, 4));
        assert_eq!(em.params.position, Some(Vec3::new(1.0, 2.0, 3.0)));
        assert_eq!(em.params.size, Some(2.0));
        // A colour made at run time is the vector it holds (it was ignored: a table).
        assert_eq!(
            em.params.color.map(|(c, a)| ([c.r, c.g, c.b], a)),
            Some(([1.0, 0.0, 0.0], 0.5))
        );
        // Paused for frames 1 and 2, resumed in 3 (its step comes after the update): its
        // quarter-second particles go in frame 5.
        assert_eq!(
            texts(&mut rt),
            [
                "paused  true  4  true",
                "resumed  false  4",
                "stopped  5  0",
            ]
        );
    }

    /// An asset field (a Texture()) set on a component's asset field: its GUID goes in; an
    /// entity field set on one still takes the entity.
    #[test]
    fn components_take_assets_from_fields() {
        use umbara_scene::components::{ScriptField, ScriptValue};
        let dir = temp("assetfield");
        let path = write(
            &dir,
            "marks.luau",
            r#"local M = GameScript()
M.hole = Texture()
function M:start()
    local d = Scene.spawn("Hole")
    d:add_component("Decal")
    local decal = d:get_component("Decal")
    decal.texture = self.hole
    print(decal.texture)
end
return M
"#,
        );
        let mut scene = Scene::new("t");
        let e = scene.spawn("Marks", None);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot {
                    fields: vec![ScriptField {
                        name: "hole".into(),
                        value: ScriptValue::Asset("hole-guid".into()),
                    }],
                    ..ScriptSlot::new(ScriptRef::new("m"))
                }],
            },
        );
        let source = |_: &str| ScriptCode::read(&path, &dir);
        let rt = Runtime::new(&scene, &source);
        let Ok(mut rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        rt.update(&mut scene, 0.1, &Input::default());
        let logs: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
        assert_eq!(logs, ["hole-guid"], "{logs:?}");
    }

    /// Deterministic (local): the same game fed the same input, but in frames of different
    /// lengths (steady at 60, or uneven), ends exactly the same: crates fallen on each other,
    /// a character walked by a script with random turns, a key pressed in a frame too short
    /// for a step heard all the same.
    #[test]
    fn cross_platform_games_do_their_maths_the_same_everywhere() {
        let scene = Scene::new("t");
        let source = |_: &str| -> Result<ScriptCode, String> { Err("none".into()) };
        let Ok(mut rt) = Runtime::new(&scene, &source) else {
            unreachable!()
        };
        let eval =
            |rt: &Runtime, code: &str| -> f64 { rt.lua.load(code).eval().unwrap_or(f64::NAN) };
        let native = eval(&rt, "return math.sin(1.234)");
        rt.set_physics_settings(&umbara_scene::settings::PhysicsSettings {
            determinism: umbara_scene::settings::Determinism::CrossPlatform,
            ..Default::default()
        });
        assert!(rt.lockstep(), "in fixed steps, as Local");
        assert_eq!(
            eval(&rt, "return math.sin(1.234)").to_bits(),
            libm::sin(1.234).to_bits()
        );
        assert_eq!(
            eval(&rt, "return math.atan(1, -2)").to_bits(),
            libm::atan2(1.0, -2.0).to_bits()
        );
        assert_eq!(eval(&rt, "return math.log(8, 2)"), 3.0);
        assert_eq!(
            eval(&rt, "return math.pow(2, 0.5)").to_bits(),
            libm::pow(2.0, 0.5).to_bits()
        );
        let angle = eval(
            &rt,
            "return vector.angle(vector.create(1, 0, 0), vector.create(0, 1, 0))",
        );
        assert!((angle - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        // Still read-only to scripts.
        assert!(rt.lua.load("math.sin = nil").exec().is_err());
        // The same before the setting: every game's maths are portable.
        assert_eq!(native.to_bits(), libm::sin(1.234).to_bits());
    }

    #[test]
    fn deterministic_games_repeat_whatever_the_frames() {
        use umbara_scene::components::{CharacterController, Collider, RigidBody};
        use umbara_scene::settings::{Determinism, PhysicsSettings};
        let dir = temp("lockstep");
        let path = write(
            &dir,
            "walker.luau",
            r#"--!strict
local Walker = GameScript()
function Walker:start()
    self.turn = 0
    self.jumps = 0
end
function Walker:update(dt: number)
    self.turn += (math.random() - 0.5) * dt * 4
    if Input.key_pressed("space") then
        self.jumps += 1
        Log.info("jump", self.jumps)
    end
    local d = vector.create(math.sin(self.turn), 0, -math.cos(self.turn))
    self.character:move(d * 3 * dt + vector.create(0, -2 * dt, 0))
end
return Walker
"#,
        );
        let world = || {
            let mut scene = Scene::new("t");
            let ground = scene.spawn("Ground", None);
            scene.set_transform(ground, Transform::from_position(Vec3::new(0.0, -0.5, 0.0)));
            scene.insert(
                ground,
                Collider {
                    fit_to_mesh: false,
                    size: Vec3::new(40.0, 1.0, 40.0),
                    ..Default::default()
                },
            );
            for i in 0..6 {
                let c = scene.spawn(&format!("Crate {i}"), None);
                let at = Vec3::new(3.0 + 0.3 * i as f32, 1.0 + 1.1 * i as f32, 0.2 * i as f32);
                scene.set_transform(c, Transform::from_position(at));
                scene.insert(c, RigidBody::default());
                scene.insert(
                    c,
                    Collider {
                        fit_to_mesh: false,
                        ..Default::default()
                    },
                );
            }
            let w = scene.spawn("Walker", None);
            scene.insert(w, CharacterController::default());
            scene.insert(
                w,
                Scripts {
                    slots: vec![ScriptSlot::new(ScriptRef::new("w"))],
                },
            );
            scene
        };
        let settings = PhysicsSettings {
            determinism: Determinism::Local,
            ..Default::default()
        };
        let play = |frames: &[f32]| {
            let mut scene = world();
            let source = |_: &str| ScriptCode::read(&path, &dir);
            let rt = Runtime::new(&scene, &source);
            let Ok(mut rt) = rt else {
                unreachable!("{:?}", rt.err());
            };
            rt.set_physics_settings(&settings);
            let mut t = 0.0f32;
            let mut pressed = false;
            for &dt in frames {
                let mut input = Input::default();
                // Space goes down once, in the first frame past a second.
                if t >= 1.0 && !pressed {
                    pressed = true;
                    input.pressed.insert("space".to_owned());
                    input.down.insert("space".to_owned());
                }
                rt.update(&mut scene, dt, &input);
                t += dt;
            }
            let logs: Vec<String> = rt.take_logs().into_iter().map(|l| l.text).collect();
            let places: Vec<(String, Vec3, Quat)> = scene
                .walk()
                .into_iter()
                .map(|e| {
                    let tr = scene.transform(e);
                    (scene.name(e), tr.position, tr.rotation)
                })
                .collect();
            (logs, places)
        };
        // Three seconds: 180 steady frames, or frames of 7, 31 and 2 ms (some with no
        // step in them), going round to the same length.
        let steady = vec![1.0 / 60.0; 180];
        let mut uneven = Vec::new();
        let mut total = 0.0;
        for i in 0.. {
            let dt = [0.007, 0.031, 0.002][i % 3];
            if total + dt > 3.0 {
                uneven.push(3.0 - total);
                break;
            }
            uneven.push(dt);
            total += dt;
        }
        let (logs_a, a) = play(&steady);
        let (logs_b, b) = play(&uneven);
        assert_eq!(logs_a, ["jump  1"], "the press heard once");
        assert_eq!(logs_a, logs_b);
        let walker = a.iter().find(|(n, ..)| n == "Walker").map(|x| x.1);
        assert!(
            walker.is_some_and(|p| p.length() > 5.0),
            "it walked: {walker:?}"
        );
        assert_eq!(a, b, "the same to the last bit");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The definitions checked by the real analyzer: luau-lsp (in `tools/luau-lsp/` or on the
/// PATH; without it this is skipped). Good scripts get no diagnostics; mistakes are caught.
#[cfg(test)]
mod luau_lsp {
    use std::path::PathBuf;

    pub(crate) fn analyzer() -> Option<PathBuf> {
        let exe = if cfg!(windows) {
            "luau-lsp.exe"
        } else {
            "luau-lsp"
        };
        let tools = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/luau-lsp")
            .join(exe);
        if tools.is_file() {
            return Some(tools);
        }
        std::env::var_os("PATH").and_then(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join(exe))
                .find(|f| f.is_file())
        })
    }

    const GOOD: &str = r#"--!strict
local Player = GameScript()
Player.speed = Range(5, 0, 20)
Player.target = Entity()
Player.bullet = Prefab()
Player.step = AudioClip()

function Player:start()
    self.audio.volume = 0.5
    self.audio:play()
    if not self.audio.is_playing then
        self.audio:play_one_shot(self.step, 0.5)
    end
    Audio.play_clip_at("boom", self.transform.world_position)
    Audio.volume = 0.8
    Save.set("best", (Save.get("best", 0) :: number) + 1)
    Save.set("inventory", { "sword", "shield" })
    if Save.has("best") and #Save.slots() > 0 then
        Save.slot = "slot 2"
        Save.write()
    end
    self.entity.tag = "Player"
    self.entity.layer = Layers.index("Water") or 0
    Input.on("Jump", function(value, context)
        print(context.action, context.phase, value)
    end)
    self:start_coroutine(function()
        wait(1)
        Scene.instantiate(self.bullet, self.transform.world_position)
    end)
end

function Player:update(dt: number)
    local move: vector = Input.read("Move")
    self.transform:translate(vector.create(move.x, 0, move.y) * self.speed * dt)
    if Input.player(2).pressed("Jump") then
        print(self.entity:compare_tag("Player"), Time.frame)
    end
    for _, e in Scene.find_all_with_tag("Enemy") do
        e.active = false
    end
end

return Player
"#;

    /// What each part of the API looks like in use, checked against the definitions.
    const API: &str = r##"--!strict
local P = GameScript()
P.jump = Curve({ { 0, 0 }, { 1, 1 } })
P.tint = Gradient()
-- Keys of a time, a colour and an opacity: mixed values, in strict mode too.
P.fade = Gradient({ { 0, vector.create(1, 1, 1), 1 }, { 1, vector.create(1, 0, 0), 0 } })
local _glow = Maths.gradient({ { 0.5, vector.one } })
P.mask = LayerMask(Layers.mask("Default"))
P.skin = Material()
function P:update(dt: number)
    local col, alpha = self.tint:evaluate(Maths.ping_pong(Time.time, 1))
    local hits = Physics.raycast(vector.zero, vector.one, 10, self.mask)
    print(self.jump:evaluate(0.5) + alpha, col, hits, self.skin)
    local x, v = Maths.smooth_damp(1, 2, 0, 0.3)
    local p, pv = Maths.smooth_damp(vector.zero, vector.one, vector.zero, 0.3, 10, dt)
    local n: number = Maths.move_towards(x, 3, v) + Maths.delta_angle(10, 20) + Maths.wrap(5, 2)
    local w: vector = Maths.move_towards(p, pv, 1) + Maths.reflect(p, vector.one)
    local h, s, val = Maths.to_hsv(Maths.hex("#ff0000"))
    local rng = Random.new(5)
    local q: Quat = Random.rotation() * rng.rotation()
    local d: number? = Plane.new(vector.create(0, 1, 0)):raycast(w, -vector.one)
    local b = Bounds.new(vector.zero, vector.one):encapsulate(w)
    local hit = Physics.boxcast(w, vector.one, -vector.one, Quat.identity, 5) or Physics.capsulecast(w, p, 1, w)
    local m = self.character:move(w)
    Physics.ignore_collision(self.entity, m.hits[1].entity, false)
    Physics.ignore_layer_collision("Water", 3)
    if App.platform == "windows" and not App.is_editor then
        App.target_fps = 60
        Screen.fullscreen = not Screen.fullscreen
        Screen.set_resolution(Screen.resolutions()[1].width, Screen.resolution.height)
        App.quit()
    end
    Debug.draw_ray(w, hit and hit.normal or vector.one, vector.create(1, 0, 0), 2)
    Debug.draw_box(w, w, Quat.identity)
    self.renderer:set_color("base_color", w, 0.5)
    self.entity.renderer:set_texture("base_map", nil)
    Shader.set_global_float("wind", 1)
    print(self.renderer:get_property("base_color"), Shader.get_global("wind"))
    self.line:set_point(1, w)
    self.entity.trail.emitting = self.line.point_count > 2
    self.trail:clear()
    self.wheel.motor_torque = 100
    self.wheel.steer_angle = 10
    local wp, wq = self.wheel:get_world_pose()
    print(wp, wq, self.wheel.is_grounded, self.wheel.rpm, self.wheel.hit and self.wheel.hit.point)
    Scene.dont_destroy(self.entity)
    local twin = Scene.clone(self.entity) or self.entity:clone(vector.zero)
    print(twin, self.entity:get_component_in_children("Light"), #self.entity:get_components_in_children("P"), self.entity:get_component_in_parent("P"))
    print(Scene.find_object("P"), #Scene.find_objects("P"), #Scene.find_with_component("Light"))
    self.particles:emit(3, { position = w, color = vector.one, lifetime = 1 })
    self.particles:pause()
    print(self.particles.is_paused, self.particles.is_alive)
    local op = Scene.load_async("Next", true)
    op.allow_activation = op.progress > 0.5 and not op.is_done
    print(Scene.name, Scene.loaded()[1], Scene.unload("Extra"), op.error)
    local info = self.entity.animator:state_info()
    if info and info.normalized_time > 0.5 and not self.entity.animator:is_in_transition(0) then
        print(info.name, info.previous)
    end
    print(hit and hit.distance, m.below, self.character.collision_flags.above, Physics.check_box(w, w, w))
    print(n, h + s + val, q, d, b.center, Random.pick({ 1, 2 }), Maths.to_hex(b.size))
end
function P:on_pointer_click(p: PointerEvent)
    UI.focus(if UI.pointer_over_ui then UI.hovered else nil)
    print(p.position, p.delta, UI.focused)
end
function P:on_particle_system_stopped()
    self.particles:resume()
end
function P:on_application_focus(focused: boolean)
    print(focused, App.focused)
end
function P:on_controller_hit(hit: ControllerHit)
    print(hit.entity.name, hit.point, hit.move_length)
end
return P
"##;

    const BAD: &str = r#"--!strict
local Player = GameScript()
function Player:update(dt: number)
    self.entity.nmae = "x"
    self.transform:rotate(5)
end
return Player
"#;

    #[test]
    fn scripts_type_check_with_the_definitions() {
        let Some(lsp) = analyzer() else {
            eprintln!("luau-lsp not found: the type-check test is skipped");
            return;
        };
        let dir = std::env::temp_dir().join(format!("umbara-luau-lsp-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("types"));
        let defs = dir.join("types/umbara.d.luau");
        let _ = std::fs::write(&defs, super::DEFINITIONS);
        let run = |name: &str, code: &str| -> String {
            let file = dir.join(name);
            let _ = std::fs::write(&file, code);
            let out = std::process::Command::new(&lsp)
                .arg("analyze")
                .arg("--platform=standard")
                .arg(format!("--definitions={}", defs.display()))
                .arg(&file)
                .output();
            out.map(|o| {
                String::from_utf8_lossy(&o.stdout).into_owned()
                    + &String::from_utf8_lossy(&o.stderr)
            })
            .unwrap_or_default()
        };
        let diagnostics = |text: &str| -> Vec<String> {
            text.lines()
                .filter(|l| l.contains("Error") || l.contains("Failed"))
                .map(str::to_owned)
                .collect()
        };
        let good = run("Good.luau", GOOD);
        assert!(diagnostics(&good).is_empty(), "{good}");
        let api = run("Api.luau", API);
        assert!(diagnostics(&api).is_empty(), "{api}");
        let bad = run("Bad.luau", BAD);
        assert!(bad.contains("'nmae' not found"), "{bad}");
        assert!(bad.contains("Expected this to be 'vector'"), "{bad}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
