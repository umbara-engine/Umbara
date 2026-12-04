//! Scene changes scripts ask for (`Scene.load`, `load_additive`, `load_async`), and the
//! loads in progress the host tells them about.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{Lua, Table, Value};

/// A scene scripts asked for, for the host to load at the end of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneRequest {
    pub name: String,
    /// Added to the scene there is (`Scene.load_additive`), instead of replacing it.
    pub additive: bool,
    /// Loaded over the next frames, its progress told to scripts (`Scene.load_async`): the
    /// operation's number, for [`crate::Runtime::set_load_progress`].
    pub op: Option<u64>,
}

/// An asynchronous load, as scripts see it.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadOp {
    pub progress: f32,
    pub done: bool,
    /// Scripts let the loaded scene take over (true unless they say otherwise): a loading
    /// screen that waits for a key holds it.
    pub allow_activation: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Scenes {
    pub requests: Vec<SceneRequest>,
    pub ops: HashMap<u64, LoadOp>,
    next: u64,
}

/// How many ended loads are remembered (the latest): older ones read as done.
const DONE_KEPT: usize = 64;

impl Scenes {
    /// Forgets the oldest ended loads past [`DONE_KEPT`].
    pub fn prune(&mut self) {
        let mut done: Vec<u64> = self
            .ops
            .iter()
            .filter(|(_, o)| o.done)
            .map(|(&id, _)| id)
            .collect();
        if done.len() <= DONE_KEPT {
            return;
        }
        done.sort_unstable();
        for id in &done[..done.len() - DONE_KEPT] {
            self.ops.remove(id);
        }
    }
}

pub(crate) type Shared = Rc<RefCell<Scenes>>;

pub(crate) fn register(lua: &Lua, engine: &Table, scenes: Shared) -> mlua::Result<()> {
    let s = scenes.clone();
    engine.set(
        "scene_load",
        lua.create_function(move |_, (name, additive, deferred): (String, bool, bool)| {
            let mut s = s.borrow_mut();
            let op = deferred.then(|| {
                s.next += 1;
                let id = s.next;
                s.ops.insert(
                    id,
                    LoadOp {
                        progress: 0.0,
                        done: false,
                        allow_activation: true,
                        error: None,
                    },
                );
                id
            });
            // A single scene replaces what was asked before it this frame: a load over time
            // among those ends there, never loaded.
            if !additive {
                let mut replaced = Vec::new();
                s.requests.retain(|r| {
                    if !r.additive
                        && let Some(op) = r.op
                    {
                        replaced.push(op);
                    }
                    r.additive
                });
                for op in replaced {
                    if let Some(o) = s.ops.get_mut(&op) {
                        o.done = true;
                        o.error = Some(format!("another scene was loaded instead ({name})"));
                    }
                }
                s.prune();
            }
            s.requests.push(SceneRequest { name, additive, op });
            Ok(op)
        })?,
    )?;
    let s = scenes;
    engine.set(
        "load_op",
        lua.create_function(move |lua, (id, key, v): (u64, String, Option<bool>)| {
            let mut s = s.borrow_mut();
            let next = s.next;
            let Some(op) = s.ops.get_mut(&id) else {
                // One of ours that ended long ago (and was forgotten): done.
                return Ok(match key.as_str() {
                    "progress" if id > 0 && id <= next => Value::Number(1.0),
                    "is_done" if id > 0 && id <= next => Value::Boolean(true),
                    _ => Value::Nil,
                });
            };
            Ok(match key.as_str() {
                "progress" => Value::Number(f64::from(op.progress)),
                "is_done" => Value::Boolean(op.done),
                "error" => match &op.error {
                    Some(e) => Value::String(lua.create_string(e)?),
                    None => Value::Nil,
                },
                "allow_activation" => {
                    if let Some(v) = v {
                        op.allow_activation = v;
                    }
                    Value::Boolean(op.allow_activation)
                }
                _ => Value::Nil,
            })
        })?,
    )?;
    Ok(())
}
