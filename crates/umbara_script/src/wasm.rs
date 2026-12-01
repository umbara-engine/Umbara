//! WebAssembly modules as scripts: a `.wasm` file in a Scripts slot runs like a Luau script
//! (`start`, `physics_update(dt)`, `update(dt)`, `on_destroy`), written in any language that
//! compiles to WebAssembly (Rust, C, C++, Zig, AssemblyScript…).
//!
//! Modules are interpreted ([wasmi]: pure Rust, the same on desktops, phones and the browser,
//! deterministic) and sandboxed: they reach the engine only through what they import from
//! `umbara` (see the docs' WebAssembly page), and each call has a budget of instructions, so a
//! module that loops forever stops with an error instead of hanging the game.
//!
//! Strings and results go through the module's own memory (its `memory` export): a string is
//! a pointer and a length (UTF-8), a result a pointer the engine writes `f32`s at.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use umbara_scene::Scene;
use umbara_scene::animation::{self, AnimationTrack, KeyValue};
use umbara_scene::components::{Color, EntityId, Scripts};
use wasmi::{Caller, Config, Engine, Extern, Instance, Linker, Module, Store};

use crate::actions::ActionsState;
use crate::input::{Input, Phase};
use crate::{Level, LogLine};

/// The instructions a call may run before it's stopped (an endless loop?): a few seconds'
/// worth.
const FUEL: u64 = if cfg!(test) {
    20_000_000
} else {
    1_000_000_000
};

/// The longest string a module may hand the engine (bytes).
const MAX_STRING: usize = 64 * 1024;

/// Whether `code` is a WebAssembly module (its magic number), not a Luau script.
pub fn is_module(code: &[u8]) -> bool {
    code.starts_with(b"\0asm")
}

/// Checks a module as the game will load it (for builds and `check`): a message saying what's
/// wrong (its imports the engine doesn't have included).
pub fn check(code: &[u8], name: &str) -> Result<(), String> {
    let engine = Engine::new(&config());
    let module = Module::new(&engine, code).map_err(|e| format!("{name}: {e}"))?;
    let known = imports();
    for import in module.imports() {
        if import.module() == "umbara" && !known.contains(&import.name()) {
            return Err(format!(
                "{name}: imports umbara.{}, which the engine doesn't have",
                import.name()
            ));
        }
    }
    Ok(())
}

/// What a module is, for the Inspector: the functions it exports (those the engine calls
/// among them) and what it imports from the engine.
pub fn describe(code: &[u8]) -> Result<(Vec<String>, Vec<String>), String> {
    let engine = Engine::new(&config());
    let module = Module::new(&engine, code).map_err(|e| e.to_string())?;
    let exports = module
        .exports()
        .filter(|e| e.ty().func().is_some())
        .map(|e| e.name().to_owned())
        .collect();
    let imports = module
        .imports()
        .map(|i| format!("{}.{}", i.module(), i.name()))
        .collect();
    Ok((exports, imports))
}

fn config() -> Config {
    let mut c = Config::default();
    c.consume_fuel(true);
    c
}

/// What modules' calls see: the scene (moved in for the calls, out after), whose script runs,
/// the time and the input.
pub struct Host {
    scene: Scene,
    entity: EntityId,
    /// The script's name, for errors.
    name: String,
    time: f64,
    frame: u64,
    input: Input,
    /// Each action as it is this frame (player 1): its value, held, pressed, released.
    actions: HashMap<String, ([f32; 2], bool, bool, bool)>,
    logs: Rc<RefCell<Vec<LogLine>>>,
    /// Entities modules asked to destroy (at the frame's end, as scripts' are).
    destroys: Vec<EntityId>,
}

impl Host {
    /// The entity a handle names: 0 is the script's own.
    fn entity(&self, e: i64) -> Option<umbara_scene::Entity> {
        let id = if e == 0 {
            self.entity
        } else {
            EntityId(e as u64)
        };
        self.scene.entity(id)
    }

    fn log(&self, level: Level, text: String) {
        self.logs.borrow_mut().push(LogLine { level, text });
    }
}

/// The module's memory, from inside a call.
fn memory(caller: &Caller<'_, Host>) -> Option<wasmi::Memory> {
    caller.get_export("memory").and_then(Extern::into_memory)
}

/// A string the module handed over.
fn string(caller: &Caller<'_, Host>, ptr: i32, len: i32) -> Option<String> {
    let (ptr, len) = (usize::try_from(ptr).ok()?, usize::try_from(len).ok()?);
    if len > MAX_STRING {
        return None;
    }
    let mut buf = vec![0u8; len];
    memory(caller)?.read(caller, ptr, &mut buf).ok()?;
    String::from_utf8(buf).ok()
}

/// Writes `values` at `ptr` in the module's memory (nothing for a null pointer). False when
/// it doesn't fit.
fn write(caller: &mut Caller<'_, Host>, ptr: i32, values: &[f32]) -> bool {
    if ptr == 0 {
        return true;
    }
    let Ok(at) = usize::try_from(ptr) else {
        return false;
    };
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    memory(caller).is_some_and(|m| m.write(caller, at, &bytes).is_ok())
}

/// A property of an entity (`Component.field`) as numbers: 1 for a number or a bool, 3 for
/// a vector or a colour (and its alpha, a fourth, when it has one).
fn numbers(v: &KeyValue) -> Option<Vec<f32>> {
    Some(match v {
        KeyValue::Number(n) => vec![*n],
        KeyValue::Bool(b) => vec![f32::from(u8::from(*b))],
        KeyValue::Vector(v) => vec![v.x, v.y, v.z],
        KeyValue::Color(c) => vec![c.r, c.g, c.b],
        KeyValue::Rotation(q) => {
            let (y, x, z) = q.to_euler(glam::EulerRot::YXZ);
            vec![x.to_degrees(), y.to_degrees(), z.to_degrees()]
        }
        KeyValue::Text(_) => return None,
    })
}

fn read(scene: &Scene, e: umbara_scene::Entity, property: &str) -> Option<KeyValue> {
    let track = AnimationTrack {
        path: String::new(),
        property: property.to_owned(),
        keys: Vec::new(),
    };
    animation::read(scene, e, &track)
}

/// Sets `property` to `values`, as the kind of value it holds now.
fn set(scene: &Scene, e: umbara_scene::Entity, property: &str, values: &[f32]) -> bool {
    let Some(now) = read(scene, e, property) else {
        return false;
    };
    let at = |i: usize| values.get(i).copied().unwrap_or(0.0);
    let value = match now {
        KeyValue::Number(_) => KeyValue::Number(at(0)),
        KeyValue::Bool(_) => KeyValue::Bool(at(0) != 0.0),
        KeyValue::Vector(_) | KeyValue::Rotation(_) => {
            KeyValue::Vector(glam::Vec3::new(at(0), at(1), at(2)))
        }
        KeyValue::Color(_) => KeyValue::Color(Color::rgb(at(0), at(1), at(2))),
        KeyValue::Text(_) => return false,
    };
    animation::set_value(
        scene,
        e,
        "",
        property,
        &value,
        &mut animation::Bindings::default(),
    )
}

/// The transform property a `get_vec3`/`set_vec3` code means.
fn transform_part(what: i32) -> Option<&'static str> {
    match what {
        0 => Some("Transform.position"),
        1 => Some("Transform.rotation"),
        2 => Some("Transform.scale"),
        _ => None,
    }
}

/// The names of what modules can import from `umbara`.
fn imports() -> Vec<&'static str> {
    vec![
        "log",
        "entity",
        "find",
        "parent",
        "time",
        "frame",
        "get_active",
        "set_active",
        "get_vec3",
        "set_vec3",
        "get_value",
        "set_value",
        "key",
        "action",
        "mouse",
        "destroy",
    ]
}

/// The engine's functions, as modules import them from `umbara`.
fn linker(engine: &Engine) -> Result<Linker<Host>, wasmi::errors::LinkerError> {
    let mut l = Linker::new(engine);
    // log(level, text, len): 0 info, 1 warning, 2 error.
    l.func_wrap(
        "umbara",
        "log",
        |caller: Caller<'_, Host>, level: i32, ptr: i32, len: i32| {
            let text = string(&caller, ptr, len).unwrap_or_default();
            let level = match level {
                1 => Level::Warning,
                2 => Level::Error,
                _ => Level::Info,
            };
            caller.data().log(level, text);
        },
    )?;
    // entity() -> the script's own entity.
    l.func_wrap("umbara", "entity", |caller: Caller<'_, Host>| -> i64 {
        caller.data().entity.0 as i64
    })?;
    // find(name, len) -> an entity by name (0: none).
    l.func_wrap(
        "umbara",
        "find",
        |caller: Caller<'_, Host>, ptr: i32, len: i32| -> i64 {
            let Some(name) = string(&caller, ptr, len) else {
                return 0;
            };
            let scene = &caller.data().scene;
            scene.find(&name).map_or(0, |e| scene.id(e).0 as i64)
        },
    )?;
    // parent(e) -> its parent (0: none).
    l.func_wrap(
        "umbara",
        "parent",
        |caller: Caller<'_, Host>, e: i64| -> i64 {
            let h = caller.data();
            h.entity(e)
                .and_then(|e| h.scene.parent(e))
                .map_or(0, |p| h.scene.id(p).0 as i64)
        },
    )?;
    l.func_wrap("umbara", "time", |caller: Caller<'_, Host>| -> f64 {
        caller.data().time
    })?;
    l.func_wrap("umbara", "frame", |caller: Caller<'_, Host>| -> i64 {
        caller.data().frame as i64
    })?;
    // get_active(e) -> 1 on, 0 off (or no such entity).
    l.func_wrap(
        "umbara",
        "get_active",
        |caller: Caller<'_, Host>, e: i64| -> i32 {
            let h = caller.data();
            i32::from(h.entity(e).is_some_and(|e| h.scene.is_active(e)))
        },
    )?;
    l.func_wrap(
        "umbara",
        "set_active",
        |mut caller: Caller<'_, Host>, e: i64, on: i32| -> i32 {
            let h = caller.data_mut();
            let Some(e) = h.entity(e) else {
                return 0;
            };
            h.scene.set_active(e, on != 0);
            1
        },
    )?;
    // get_vec3(e, what, out) -> 1 when written: 0 position, 1 rotation (degrees), 2 scale
    // (local), 3 the position in the world.
    l.func_wrap(
        "umbara",
        "get_vec3",
        |mut caller: Caller<'_, Host>, e: i64, what: i32, out: i32| -> i32 {
            let v = {
                let h = caller.data();
                let Some(e) = h.entity(e) else {
                    return 0;
                };
                if what == 3 {
                    let p = h.scene.global_matrix(e).w_axis;
                    vec![p.x, p.y, p.z]
                } else {
                    let Some(v) = transform_part(what)
                        .and_then(|p| read(&h.scene, e, p))
                        .and_then(|v| numbers(&v))
                    else {
                        return 0;
                    };
                    v
                }
            };
            i32::from(write(&mut caller, out, &v))
        },
    )?;
    // set_vec3(e, what, x, y, z) -> 1 when set (0 position, 1 rotation, 2 scale).
    l.func_wrap(
        "umbara",
        "set_vec3",
        |caller: Caller<'_, Host>, e: i64, what: i32, x: f32, y: f32, z: f32| -> i32 {
            let h = caller.data();
            let (Some(e), Some(p)) = (h.entity(e), transform_part(what)) else {
                return 0;
            };
            i32::from(set(&h.scene, e, p, &[x, y, z]))
        },
    )?;
    // get_value(e, property, len, out) -> how many numbers it wrote (0: no such property):
    // `Light.intensity`, `Mesh Renderer.color`…
    l.func_wrap(
        "umbara",
        "get_value",
        |mut caller: Caller<'_, Host>, e: i64, ptr: i32, len: i32, out: i32| -> i32 {
            let Some(property) = string(&caller, ptr, len) else {
                return 0;
            };
            let v = {
                let h = caller.data();
                let Some(e) = h.entity(e) else {
                    return 0;
                };
                match read(&h.scene, e, &property).and_then(|v| numbers(&v)) {
                    Some(v) => v,
                    None => return 0,
                }
            };
            if write(&mut caller, out, &v) {
                v.len() as i32
            } else {
                0
            }
        },
    )?;
    // set_value(e, property, len, x, y, z) -> 1 when set.
    l.func_wrap(
        "umbara",
        "set_value",
        |caller: Caller<'_, Host>, e: i64, ptr: i32, len: i32, x: f32, y: f32, z: f32| -> i32 {
            let Some(property) = string(&caller, ptr, len) else {
                return 0;
            };
            let h = caller.data();
            let Some(e) = h.entity(e) else {
                return 0;
            };
            i32::from(set(&h.scene, e, &property, &[x, y, z]))
        },
    )?;
    // key(name, len, phase) -> 1 when it holds: 0 held, 1 pressed this frame, 2 released.
    l.func_wrap(
        "umbara",
        "key",
        |caller: Caller<'_, Host>, ptr: i32, len: i32, phase: i32| -> i32 {
            let Some(name) = string(&caller, ptr, len) else {
                return 0;
            };
            let phase = match phase {
                1 => Phase::Pressed,
                2 => Phase::Released,
                _ => Phase::Down,
            };
            i32::from(caller.data().input.key(&name, phase))
        },
    )?;
    // action(name, len, out) -> 1 held, 2 pressed, 4 released (added); its value (x, y) at
    // `out`.
    l.func_wrap(
        "umbara",
        "action",
        |mut caller: Caller<'_, Host>, ptr: i32, len: i32, out: i32| -> i32 {
            let Some(name) = string(&caller, ptr, len) else {
                return 0;
            };
            let Some((v, held, pressed, released)) = caller.data().actions.get(&name).copied()
            else {
                return 0;
            };
            write(&mut caller, out, &v);
            i32::from(held) | i32::from(pressed) << 1 | i32::from(released) << 2
        },
    )?;
    // destroy(e) -> 1: it (and what's under it) goes at the frame's end.
    l.func_wrap(
        "umbara",
        "destroy",
        |mut caller: Caller<'_, Host>, e: i64| -> i32 {
            let h = caller.data_mut();
            let Some(e) = h.entity(e) else {
                return 0;
            };
            let id = h.scene.id(e);
            h.destroys.push(id);
            1
        },
    )?;
    // mouse(out): where the pointer is and how far it moved (x, y, dx, dy, points).
    l.func_wrap(
        "umbara",
        "mouse",
        |mut caller: Caller<'_, Host>, out: i32| -> i32 {
            let i = &caller.data().input;
            let v = [i.mouse[0], i.mouse[1], i.mouse_delta[0], i.mouse_delta[1]];
            i32::from(write(&mut caller, out, &v))
        },
    )?;
    Ok(l)
}

/// A module loaded: what it is, its name, its file (reloaded when it changes).
struct Loaded {
    module: Module,
    name: String,
    file: Option<PathBuf>,
    modified: Option<SystemTime>,
}

/// A module running for an entity's script slot.
struct Running {
    entity: EntityId,
    slot: usize,
    guid: String,
    instance: Instance,
    started: bool,
    failed: bool,
}

/// The modules the scene's scripts name, and their instances.
pub struct Modules {
    store: Store<Host>,
    linker: Option<Linker<Host>>,
    loaded: HashMap<String, Result<Loaded, String>>,
    running: Vec<Running>,
}

impl Modules {
    pub fn new(logs: Rc<RefCell<Vec<LogLine>>>) -> Modules {
        let engine = Engine::new(&config());
        let host = Host {
            scene: Scene::new(""),
            entity: EntityId(0),
            name: String::new(),
            time: 0.0,
            frame: 0,
            input: Input::default(),
            actions: HashMap::new(),
            logs,
            destroys: Vec::new(),
        };
        let linker = linker(&engine).ok();
        Modules {
            store: Store::new(&engine, host),
            linker,
            loaded: HashMap::new(),
            running: Vec::new(),
        }
    }

    /// Loads module `guid` (named `name`, from `file` if it has one).
    pub fn load(
        &mut self,
        guid: &str,
        name: &str,
        code: &[u8],
        file: Option<PathBuf>,
    ) -> Result<(), String> {
        let loaded = Module::new(self.store.engine(), code)
            .map(|module| Loaded {
                module,
                name: name.to_owned(),
                modified: file
                    .as_ref()
                    .and_then(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok()),
                file,
            })
            .map_err(|e| format!("{name}: {e}"));
        let result = loaded.as_ref().map(|_| ()).map_err(Clone::clone);
        self.loaded.insert(guid.to_owned(), loaded);
        result
    }

    /// Whether `guid` is a module (loaded, or that failed to).
    pub fn knows(&self, guid: &str) -> bool {
        self.loaded.contains_key(guid)
    }

    /// An instance of module `guid` for slot `slot` of entity `entity` (none if it has one).
    pub fn instantiate(&mut self, entity: EntityId, slot: usize, guid: &str) -> Result<(), String> {
        if self
            .running
            .iter()
            .any(|r| r.entity == entity && r.slot == slot)
        {
            return Ok(());
        }
        let Some(Ok(loaded)) = self.loaded.get(guid) else {
            return Ok(());
        };
        let Some(linker) = &self.linker else {
            return Err("WebAssembly modules can't run: the engine's functions are missing".into());
        };
        let _ = self.store.set_fuel(FUEL);
        let instance = linker
            .instantiate_and_start(&mut self.store, &loaded.module)
            .map_err(|e| format!("{}: {e}", loaded.name))?;
        self.running.push(Running {
            entity,
            slot,
            guid: guid.to_owned(),
            instance,
            started: false,
            failed: false,
        });
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.running.is_empty()
    }

    /// How many run.
    pub fn count(&self) -> usize {
        self.running.iter().filter(|r| !r.failed).count()
    }

    /// The frame's time and input, for the calls to come.
    pub fn begin_frame(&mut self, time: f64, frame: u64, input: &Input, actions: &ActionsState) {
        if self.running.is_empty() {
            return;
        }
        let h = self.store.data_mut();
        h.time = time;
        h.frame = frame;
        h.input = input.clone();
        h.actions.clear();
        for map in &actions.asset().maps {
            for a in &map.actions {
                let (v, _) = actions.value(0, &a.name);
                h.actions.insert(
                    a.name.clone(),
                    (
                        [v.x, v.y],
                        actions.held(0, &a.name),
                        actions.pressed(0, &a.name),
                        actions.released(0, &a.name),
                    ),
                );
            }
        }
    }

    /// Calls `function` (with `dt`, if given) on the instances `which` picks whose entity is
    /// active and whose slot is on; an instance whose call fails stops, reported once.
    fn call(
        &mut self,
        scene: &mut Scene,
        function: &str,
        dt: Option<f32>,
        which: &dyn Fn(&Running) -> bool,
    ) {
        if self.running.is_empty() {
            return;
        }
        std::mem::swap(scene, &mut self.store.data_mut().scene);
        for r in self.running.iter_mut().filter(|r| !r.failed && which(r)) {
            let runs = {
                let s = &self.store.data().scene;
                s.entity(r.entity).is_some_and(|e| {
                    s.active_in_hierarchy(e)
                        && s.get::<Scripts>(e)
                            .and_then(|sc| sc.slots.get(r.slot).map(|slot| slot.enabled))
                            .unwrap_or(false)
                })
            };
            if !runs && function != "on_destroy" {
                continue;
            }
            if function == "start" {
                r.started = true;
            }
            let name = self
                .loaded
                .get(&r.guid)
                .and_then(|l| l.as_ref().ok())
                .map_or_else(String::new, |l| l.name.clone());
            {
                let h = self.store.data_mut();
                h.entity = r.entity;
                h.name.clone_from(&name);
            }
            let _ = self.store.set_fuel(FUEL);
            let result = match dt {
                Some(dt) => match r.instance.get_typed_func::<f32, ()>(&self.store, function) {
                    Ok(f) => f.call(&mut self.store, dt),
                    Err(_) => continue,
                },
                None => match r.instance.get_typed_func::<(), ()>(&self.store, function) {
                    Ok(f) => f.call(&mut self.store, ()),
                    Err(_) => continue,
                },
            };
            if let Err(e) = result {
                r.failed = true;
                let why = if self.store.get_fuel().is_ok_and(|f| f == 0) {
                    "the module ran too long (an endless loop?)".to_owned()
                } else {
                    e.to_string()
                };
                self.store
                    .data()
                    .log(Level::Error, format!("{name}: {function}: {why}"));
            }
        }
        std::mem::swap(scene, &mut self.store.data_mut().scene);
    }

    /// The entities modules asked to destroy since the last call.
    pub fn take_destroys(&mut self) -> Vec<EntityId> {
        std::mem::take(&mut self.store.data_mut().destroys)
    }

    /// `start` for what hasn't started.
    pub fn start(&mut self, scene: &mut Scene) {
        self.call(scene, "start", None, &|r| !r.started);
    }

    pub fn physics_update(&mut self, scene: &mut Scene, dt: f32) {
        self.call(scene, "physics_update", Some(dt), &|r| r.started);
    }

    pub fn update(&mut self, scene: &mut Scene, dt: f32) {
        self.call(scene, "update", Some(dt), &|r| r.started);
    }

    /// `on_destroy` for the instances on `ids` (going), which then stop.
    pub fn destroyed(&mut self, scene: &mut Scene, ids: &[EntityId]) {
        if ids.is_empty() {
            return;
        }
        self.call(scene, "on_destroy", None, &|r| {
            r.started && ids.contains(&r.entity)
        });
        for r in self.running.iter_mut().filter(|r| ids.contains(&r.entity)) {
            r.failed = true;
        }
    }

    /// Keeps the instances whose entity `keep` says is still there.
    pub fn retain(&mut self, keep: impl Fn(EntityId) -> bool) {
        self.running.retain(|r| keep(r.entity));
    }

    /// Modules whose file changed: loaded again, their instances made again (they start
    /// over). Returns the files.
    pub fn hot_reload(&mut self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let changed: Vec<(String, PathBuf, String)> = self
            .loaded
            .iter()
            .filter_map(|(g, l)| {
                let l = l.as_ref().ok()?;
                let file = l.file.clone()?;
                let m = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
                (m != l.modified).then(|| (g.clone(), file, l.name.clone()))
            })
            .collect();
        for (guid, file, name) in changed {
            let code = std::fs::read(&file).unwrap_or_default();
            if let Err(e) = self.load(&guid, &name, &code, Some(file.clone())) {
                self.store.data().log(Level::Error, e);
                continue;
            }
            let again: Vec<(EntityId, usize)> = self
                .running
                .iter()
                .filter(|r| r.guid == guid)
                .map(|r| (r.entity, r.slot))
                .collect();
            self.running.retain(|r| r.guid != guid);
            for (e, slot) in again {
                if let Err(err) = self.instantiate(e, slot, &guid) {
                    self.store.data().log(Level::Error, err);
                }
            }
            out.push(file);
        }
        out
    }
}
