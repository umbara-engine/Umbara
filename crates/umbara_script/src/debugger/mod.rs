//! The Luau debugger: breakpoints (with conditions, and logpoints), stepping, the call stack,
//! variables and expressions, while a game runs — in the editor, or a built game started to be
//! debugged. Its client is Visual Studio Code (or any other speaking the Debug Adapter
//! Protocol, `serve`), or Rust code (the tests) through [`Debugger`]'s own methods.
//!
//! Stopped, the game's thread waits for the client: the editor, whose thread it is, waits with
//! it (as a game stopped in a native debugger does), until the client says to go on.
//!
//! Breakpoints cost nothing while the game runs: they're written into the scripts' bytecode,
//! where the VM stops at them. Only stepping runs the scripts instruction by instruction.

mod dap;
mod vm;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub use dap::serve;
pub(crate) use vm::{attach, compiled, forget, sync, trap_of};

/// A breakpoint on a line of a script.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Breakpoint {
    pub line: u32,
    /// Stops only where this Luau expression is true (`hp <= 0`).
    pub condition: Option<String>,
    /// A logpoint: doesn't stop, writes this to the client's console instead, `{expressions}`
    /// in it worked out (`"hit {other.name} at {speed}"`).
    pub log: Option<String>,
}

/// Why the game stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    Breakpoint,
    Step,
    /// Asked to (`pause`).
    Pause,
    /// A script's error nothing caught: stopped where it was raised.
    Error,
}

/// What the debugger tells its client.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Stopped: `text` is the error's message for an error.
    Stopped { reason: StopReason, text: String },
    /// Running again.
    Continued,
    /// A logpoint's message.
    Output(String),
}

/// A function on the call stack, the innermost first: `id` is its depth.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub id: usize,
    pub name: String,
    /// Its script, by its path in the project (`Scripts/Player.luau`); none for the engine's
    /// own functions.
    pub chunk: Option<String>,
    pub line: u32,
}

/// A frame's variables of a kind (its locals, its upvalues), by their reference.
#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    pub name: String,
    pub reference: u32,
}

/// A value, as the debugger shows it: `reference` (not 0) lists what's in it (a table's
/// fields).
#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub kind: String,
    pub reference: u32,
}

/// How to go on from a stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    Continue,
    /// To the next line, over the functions it calls.
    StepOver,
    /// To the next line, into the functions it calls.
    StepIn,
    /// Out of the function, to the line that called it.
    StepOut,
}

/// What the client asks the stopped game's thread.
pub(crate) enum Command {
    Resume(Resume),
    Stack(Sender<Vec<Frame>>),
    Scopes(usize, Sender<Vec<Scope>>),
    Variables(u32, Sender<Vec<Variable>>),
    Evaluate(String, Option<usize>, Sender<Result<Variable, String>>),
    SetVariable(u32, String, String, Sender<Result<Variable, String>>),
}

#[derive(Default)]
pub(crate) struct State {
    /// By script, its path as the client gave it (normalized: `breakpoint_key`).
    pub breakpoints: HashMap<String, Vec<Breakpoint>>,
    /// Changed each time they are: the game's thread sets them again when it sees it.
    pub version: u64,
    /// A pause asked for while running.
    pub pause: bool,
    pub break_on_errors: bool,
    pub paused: bool,
    /// A client is there: without one, nothing stops.
    pub attached: bool,
    /// Where each breakpoint went (a line without code: the next one that has some), by its
    /// script's key and its line.
    pub resolved: HashMap<(String, u32), u32>,
    /// The scripts the game has compiled, by their path in the project.
    pub chunks: Vec<String>,
}

pub(crate) struct Shared {
    pub state: Mutex<State>,
    pub commands: Mutex<Receiver<Command>>,
    send: Sender<Command>,
    events: Mutex<Option<Sender<Event>>>,
    /// The folder scripts' paths are from (the project's): where the client finds them.
    root: Mutex<Option<PathBuf>>,
}

impl Shared {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn event(&self, e: Event) {
        let events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = events.as_ref() {
            let _ = tx.send(e);
        }
    }
}

/// How long a client waits for the stopped game's thread to answer.
const ANSWER: Duration = Duration::from_secs(10);

/// The debugger: one for as long as the editor (or the game) runs, attached to each run's
/// scripts (`Runtime::new_debugged`). Cloned, the same debugger.
#[derive(Clone)]
pub struct Debugger {
    pub(crate) shared: Arc<Shared>,
}

impl Default for Debugger {
    fn default() -> Self {
        Self::new()
    }
}

impl Debugger {
    pub fn new() -> Debugger {
        let (send, commands) = mpsc::channel();
        Debugger {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    break_on_errors: true,
                    ..Default::default()
                }),
                commands: Mutex::new(commands),
                send,
                events: Mutex::new(None),
                root: Mutex::new(None),
            }),
        }
    }

    /// A client arrives: what happens is told on the channel returned (a client before it
    /// isn't told any more). Until then, and once it's gone (`detach`), nothing stops.
    pub fn connect(&self) -> Receiver<Event> {
        let (tx, rx) = mpsc::channel();
        *self.shared.events.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        self.shared.state().attached = true;
        rx
    }

    /// The client's gone: its breakpoints too, and a stopped game goes on.
    pub fn detach(&self) {
        {
            let mut s = self.shared.state();
            s.attached = false;
            s.breakpoints.clear();
            s.version += 1;
            s.pause = false;
        }
        *self.shared.events.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let _ = self.shared.send.send(Command::Resume(Resume::Continue));
    }

    pub fn is_attached(&self) -> bool {
        self.shared.state().attached
    }

    pub fn is_paused(&self) -> bool {
        self.shared.state().paused
    }

    /// The folder scripts' paths are from: the project's.
    pub fn set_root(&self, root: Option<PathBuf>) {
        *self.shared.root.lock().unwrap_or_else(|e| e.into_inner()) = root;
    }

    pub fn root(&self) -> Option<PathBuf> {
        self.shared
            .root
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// A script's breakpoints, all of them (none: it has none any more). `script` is its file
    /// (as the client knows it) or its path in the project. Answers the lines they're on: a
    /// line without code moves to the next one that has some (once the game has seen it).
    pub fn set_breakpoints(&self, script: &str, breakpoints: Vec<Breakpoint>) -> Vec<u32> {
        let key = breakpoint_key(script);
        let mut s = self.shared.state();
        let lines = breakpoints
            .iter()
            .map(|b| {
                s.resolved
                    .get(&(key.clone(), b.line))
                    .copied()
                    .unwrap_or(b.line)
            })
            .collect();
        if breakpoints.is_empty() {
            s.breakpoints.remove(&key);
        } else {
            s.breakpoints.insert(key, breakpoints);
        }
        s.version += 1;
        lines
    }

    /// Whether a script's error nothing catches stops the game (on at first).
    pub fn set_break_on_errors(&self, on: bool) {
        self.shared.state().break_on_errors = on;
    }

    /// Stops the running game at the next line of a script it runs.
    pub fn pause(&self) {
        let mut s = self.shared.state();
        if !s.paused {
            s.pause = true;
        }
    }

    /// Goes on from a stop; false when it wasn't stopped.
    pub fn resume(&self, how: Resume) -> bool {
        if !self.is_paused() {
            return false;
        }
        self.shared.send.send(Command::Resume(how)).is_ok()
    }

    /// Asks the stopped game's thread, and waits for its answer.
    fn ask<T>(&self, make: impl FnOnce(Sender<T>) -> Command) -> Option<T> {
        if !self.is_paused() {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        self.shared.send.send(make(tx)).ok()?;
        rx.recv_timeout(ANSWER).ok()
    }

    /// The call stack, the innermost function first (empty while running).
    pub fn stack(&self) -> Vec<Frame> {
        self.ask(Command::Stack).unwrap_or_default()
    }

    /// A frame's scopes: its locals, its upvalues.
    pub fn scopes(&self, frame: usize) -> Vec<Scope> {
        self.ask(|tx| Command::Scopes(frame, tx))
            .unwrap_or_default()
    }

    /// What's in a scope, or in a value (a table's fields).
    pub fn variables(&self, reference: u32) -> Vec<Variable> {
        self.ask(|tx| Command::Variables(reference, tx))
            .unwrap_or_default()
    }

    /// A Luau expression worked out in a frame (the innermost without one): its locals and
    /// upvalues in reach, as the line it stopped on sees them. A statement runs too
    /// (`self.speed = 2`).
    pub fn evaluate(&self, expression: &str, frame: Option<usize>) -> Result<Variable, String> {
        self.ask(|tx| Command::Evaluate(expression.to_owned(), frame, tx))
            .unwrap_or_else(|| Err("the game isn't stopped".into()))
    }

    /// Sets a variable (a local, an upvalue, a table's field: `name` in `reference`) to what
    /// an expression gives.
    pub fn set_variable(
        &self,
        reference: u32,
        name: &str,
        value: &str,
    ) -> Result<Variable, String> {
        self.ask(|tx| Command::SetVariable(reference, name.to_owned(), value.to_owned(), tx))
            .unwrap_or_else(|| Err("the game isn't stopped".into()))
    }

    /// Where a script is, for the client: its file (from the root), or as it's named.
    pub fn script_path(&self, chunk: &str) -> String {
        if let Some(root) = self.root() {
            // The system's separators: the same file as the client has it open.
            let path = chunk.split('/').fold(root, |p, part| p.join(part));
            return path.to_string_lossy().into_owned();
        }
        // A file the client gave breakpoints in, ending with it.
        let key = breakpoint_key(chunk);
        let s = self.shared.state();
        s.breakpoints
            .keys()
            .find(|k| ends_with_path(k, &key))
            .cloned()
            .unwrap_or_else(|| chunk.to_owned())
    }
}

/// A script's path as breakpoints are kept by: forward slashes, lower case (Windows' paths
/// aren't).
pub(crate) fn breakpoint_key(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

/// Whether the client's file `key` is the script `chunk` (both keys): the same, or ending with
/// it after a slash.
pub(crate) fn ends_with_path(key: &str, chunk: &str) -> bool {
    key == chunk
        || (key.len() > chunk.len()
            && key.ends_with(chunk)
            && key.as_bytes()[key.len() - chunk.len() - 1] == b'/')
}

/// Whether a path names a script of the project's, not one of the engine's.
pub(crate) fn is_project_script(chunk: &str) -> bool {
    !chunk.starts_with("umbara/") && !chunk.is_empty() && !chunk.starts_with('[')
}

#[cfg(test)]
mod tests;
