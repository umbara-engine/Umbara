//! The debugger in the VM: Luau's debugging hooks, its stack and its locals, through its C API
//! (`mlua` has no debugger of its own for Luau). Everything here runs on the game's thread:
//! the hooks the VM calls, and what the client asks while it's stopped in them.
// Luau's debugging API is its C API alone: every call is unsafe. Each keeps the stack as it
// found it (`Top`), and anything that may raise a Luau error runs in a `lua_pcall`.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::ffi::{CStr, CString, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use mlua::{Function, Lua, Table, ffi};
use web_time::Instant;

use super::{
    Breakpoint, Command, Event, Frame, Resume, Scope, Shared, StopReason, Variable, breakpoint_key,
    ends_with_path, is_project_script,
};

/// Where the scripts' compiled chunks are kept (in the registry), for their breakpoints: each
/// `{ name = "Scripts/Player.luau", f = chunk }`.
const CHUNKS: &str = "umbara.debug.chunks";

/// A chunk compiled: kept for its breakpoints (a debugger may come later).
pub(crate) fn compiled(lua: &Lua, f: &Function, chunk: &str) {
    let chunks = match lua.named_registry_value::<Option<Table>>(CHUNKS) {
        Ok(Some(t)) => t,
        _ => {
            let Ok(t) = lua.create_table() else {
                return;
            };
            let _ = lua.set_named_registry_value(CHUNKS, &t);
            t
        }
    };
    let Ok(entry) = lua.create_table() else {
        return;
    };
    let _ = entry.raw_set("name", chunk);
    let _ = entry.raw_set("f", f);
    let _ = chunks.raw_push(entry);
    // Its breakpoints set now: it may run before the next frame.
    let main = main_of(lua);
    if with_session(main, |_| ()).is_some() {
        // SAFETY: the thread compiling it, not in the VM's middle (a Rust function's).
        unsafe { apply_breakpoints(main, lua.state()) };
    }
}

/// The VM's state while it runs with a debugger: one per Luau state (`main`).
struct Session {
    shared: Arc<Shared>,
    /// The scripts' time limit, held off while stopped.
    deadline: Rc<RefCell<Instant>>,
    budget: Duration,
    /// The breakpoints' version set in the bytecode, and the lines set in each chunk (by its
    /// index in `CHUNKS`), and how many chunks there were then.
    version: u64,
    chunks: usize,
    applied: HashMap<i64, BTreeSet<u32>>,
    /// Each chunk's lines that have code, found when it's first seen.
    lines: HashMap<i64, Vec<u32>>,
    /// Every line of the project's chunks has a breakpoint set (`step`): stepping stops at
    /// them, since Luau's single-stepping starts only with the next call from outside.
    everywhere: bool,
    /// Counted at each frame's start: a step out of a callback stops in the next one.
    frame: u64,
    /// Where each call last hit a breakpoint (`position`), by its thread and its call's
    /// record: its line's next instructions, which have one each, don't hit it again (after
    /// the functions it calls on the way, either).
    last_hit: HashMap<(usize, usize), (Position, c_int)>,
    /// Whether `position` reads this build's Luau right (checked when attached).
    positions: bool,
    step: Option<Step>,
    /// A pause asked for: stop at the next line of a script.
    pausing: bool,
    /// Where it last stopped single-stepping (a pause): a breakpoint on that instruction,
    /// hit next, doesn't stop it again.
    stepped_to: Option<(Position, c_int, c_int)>,
}

#[derive(Clone, Copy)]
struct Step {
    how: Resume,
    thread: usize,
    depth: c_int,
    line: c_int,
    frame: u64,
}

impl Step {
    /// Whether stepping stops on `line` of a project's script, `depth` deep in `thread`.
    fn stops(&self, thread: usize, depth: c_int, line: c_int, frame: u64) -> bool {
        if thread != self.thread || frame != self.frame {
            return true;
        }
        match self.how {
            Resume::Continue => false,
            Resume::StepIn => depth != self.depth || line != self.line,
            Resume::StepOver => depth < self.depth || (depth == self.depth && line != self.line),
            Resume::StepOut => depth < self.depth,
        }
    }
}

/// Where a thread is: its call's record, the function's prototype, the instruction.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Position {
    thread: usize,
    call: usize,
    proto: usize,
    pc: usize,
}

const WORD: usize = std::mem::size_of::<usize>();
/// `lua_State`: a byte each for its type, its mark, its memory category, its status, its
/// allocations' category, `isactive` and `singlestep`; then `top`, `base`, `global`, `ci`.
const STATE_TOP: usize = 8;
const STATE_BASE: usize = 8 + WORD;
const STATE_CI: usize = 8 + 3 * WORD;
/// `CallInfo`: `base`, `func`, `top`, `p`, `savedpc`.
const CALL_PROTO: usize = 3 * WORD;
const CALL_PC: usize = 4 * WORD;

/// Where `l` is. Luau's API doesn't tell (a breakpoint is hit by each instruction of its
/// line: only the first of them stops), so it's read from its structures.
///
/// SAFETY: `l` a valid state, laid out as `positions_work` found.
unsafe fn position(l: *mut ffi::lua_State) -> Position {
    unsafe {
        let state = l as *const u8;
        let call = state.add(STATE_CI).cast::<*const u8>().read_unaligned();
        if call.is_null() {
            return Position {
                thread: l as usize,
                call: 0,
                proto: 0,
                pc: 0,
            };
        }
        Position {
            thread: l as usize,
            call: call as usize,
            proto: call.add(CALL_PROTO).cast::<usize>().read_unaligned(),
            pc: call.add(CALL_PC).cast::<usize>().read_unaligned(),
        }
    }
}

/// Whether `position` reads this Luau's structures: its stack's top and base where they're
/// expected, three values apart once three are pushed, and its call's base the same.
///
/// SAFETY: `l` a valid state, not running.
unsafe fn positions_work(l: *mut ffi::lua_State) -> bool {
    unsafe {
        let _top = Top::new(l);
        if ffi::lua_checkstack(l, 3) == 0 {
            return false;
        }
        let at = |offset: usize| {
            (l as *const u8)
                .add(offset)
                .cast::<usize>()
                .read_unaligned()
        };
        let before = ffi::lua_gettop(l);
        for _ in 0..3 {
            ffi::lua_pushnil(l);
        }
        let (top, base) = (at(STATE_TOP), at(STATE_BASE));
        let call = at(STATE_CI) as *const u8;
        let slot = top.wrapping_sub(base) / ((before + 3).max(1) as usize);
        !call.is_null()
            && top > base
            && (slot == 16 || slot == 8 + WORD)
            && (top - base) == slot * (before + 3) as usize
            && call.cast::<usize>().read_unaligned() == base
    }
}

thread_local! {
    static SESSIONS: RefCell<HashMap<usize, Session>> = RefCell::new(HashMap::new());
    /// In a hook: what the debugger runs itself (an expression) isn't stepped through.
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
}

fn main_of(lua: &Lua) -> *mut ffi::lua_State {
    // SAFETY: the state is mlua's own, alive while `lua` is.
    unsafe { ffi::lua_mainthread(lua.state()) }
}

/// The debugger attached to a Luau state: its hooks set, and its chunks' breakpoints. Its
/// scripts run interpreted (native code can't stop at breakpoints or step).
pub(crate) fn attach(
    lua: &Lua,
    shared: Arc<Shared>,
    deadline: Rc<RefCell<Instant>>,
    budget: Duration,
) {
    #[cfg(not(target_arch = "wasm32"))]
    lua.enable_jit(false);
    let main = main_of(lua);
    // SAFETY: the callbacks are the main state's, shared by its threads; mlua uses others
    // (interrupt, userthread) and the userdata, not these.
    unsafe {
        let cb = ffi::lua_callbacks(main);
        (*cb).debugbreak = Some(on_break);
        (*cb).debugstep = Some(on_step);
    }
    let _ = make_trap(lua);
    SESSIONS.with(|s| {
        s.borrow_mut().insert(
            main as usize,
            Session {
                shared,
                deadline,
                budget,
                version: u64::MAX,
                chunks: 0,
                applied: HashMap::new(),
                lines: HashMap::new(),
                everywhere: false,
                frame: 0,
                last_hit: HashMap::new(),
                // SAFETY: the main state, not running.
                positions: unsafe { positions_work(main) },
                step: None,
                pausing: false,
                stepped_to: None,
            },
        )
    });
    sync(lua);
}

/// The state's gone (its runtime dropped).
pub(crate) fn forget(lua: &Lua) {
    let main = main_of(lua) as usize;
    SESSIONS.with(|s| s.borrow_mut().remove(&main));
}

/// At a frame's start: breakpoints changed set in the bytecode, a pause asked for begun.
pub(crate) fn sync(lua: &Lua) {
    let main = main_of(lua);
    let Some(shared) = with_session(main, |s| s.shared.clone()) else {
        return;
    };
    let pause = {
        let mut st = shared.state();
        std::mem::take(&mut st.pause) && st.attached
    };
    with_session(main, |s| s.frame += 1);
    // SAFETY: the main state, not running (between frames).
    unsafe { apply_breakpoints(main, main) };
    if pause {
        with_session(main, |s| s.pausing = true);
        // SAFETY: as above.
        unsafe { ffi::lua_singlestep(main, 1) };
    }
}

fn with_session<R>(main: *mut ffi::lua_State, f: impl FnOnce(&mut Session) -> R) -> Option<R> {
    SESSIONS.with(|s| s.borrow_mut().get_mut(&(main as usize)).map(f))
}

/// The stack as it was, put back when dropped.
struct Top {
    l: *mut ffi::lua_State,
    top: c_int,
}

impl Top {
    /// SAFETY: `l` a valid state.
    unsafe fn new(l: *mut ffi::lua_State) -> Top {
        Top {
            l,
            top: unsafe { ffi::lua_gettop(l) },
        }
    }
}

impl Drop for Top {
    fn drop(&mut self) {
        // SAFETY: the state it was made for, still running this.
        unsafe { ffi::lua_settop(self.l, self.top) };
    }
}

/// A C string as Rust's (empty for null).
///
/// SAFETY: `p` null or a valid C string.
unsafe fn text(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

/// A chunk's name, without Luau's `@`.
fn chunk_name(source: &str) -> String {
    source.strip_prefix('@').unwrap_or(source).to_owned()
}

/// The breakpoints' lines wanted in a chunk (all of a client's files that are it).
fn wanted_lines(
    breakpoints: &HashMap<String, Vec<Breakpoint>>,
    chunk: &str,
) -> (BTreeSet<u32>, Option<String>) {
    let key = breakpoint_key(chunk);
    let mut lines = BTreeSet::new();
    let mut file = None;
    for (k, list) in breakpoints {
        if ends_with_path(k, &key) {
            lines.extend(list.iter().map(|b| b.line));
            file = Some(k.clone());
        }
    }
    (lines, file)
}

/// Sets the breakpoints changed since they were last set, in every chunk compiled (and the
/// functions in it).
///
/// SAFETY: `l` a thread of `main`'s, running this (or not running).
unsafe fn apply_breakpoints(main: *mut ffi::lua_State, l: *mut ffi::lua_State) {
    let Some((shared, done, known, was_everywhere, everywhere)) = with_session(main, |s| {
        (
            s.shared.clone(),
            s.version,
            s.chunks,
            s.everywhere,
            s.step.is_some(),
        )
    }) else {
        return;
    };
    let (version, breakpoints) = {
        let st = shared.state();
        (st.version, st.breakpoints.clone())
    };
    let count = unsafe {
        let _top = Top::new(l);
        ffi::lua_checkstack(l, 2);
        if ffi::lua_getfield(l, ffi::LUA_REGISTRYINDEX, c"umbara.debug.chunks".as_ptr())
            == ffi::LUA_TTABLE
        {
            ffi::lua_objlen(l, -1)
        } else {
            0
        }
    };
    // Nothing new: neither breakpoints, chunks nor stepping.
    if version == done && count == known && everywhere == was_everywhere {
        return;
    }
    let Some((mut applied, mut code)) = with_session(main, |s| {
        (std::mem::take(&mut s.applied), std::mem::take(&mut s.lines))
    }) else {
        return;
    };
    let mut resolved = Vec::new();
    let mut names = Vec::new();
    unsafe {
        let _top = Top::new(l);
        ffi::lua_checkstack(l, 8);
        if ffi::lua_getfield(l, ffi::LUA_REGISTRYINDEX, c"umbara.debug.chunks".as_ptr())
            == ffi::LUA_TTABLE
        {
            let n = ffi::lua_objlen(l, -1) as i64;
            for i in 1..=n {
                ffi::lua_rawgeti(l, -1, i as _);
                ffi::lua_rawgetfield(l, -1, c"name".as_ptr());
                let name = text(ffi::lua_tostring(l, -1));
                ffi::lua_settop(l, -2);
                names.push(name.clone());
                if ffi::lua_rawgetfield(l, -1, c"f".as_ptr()) == ffi::LUA_TFUNCTION {
                    // First seen: nothing set in it yet, so asking clears nothing.
                    let lines = code.entry(i).or_insert_with(|| code_lines(l));
                    let (requested, file) = wanted_lines(&breakpoints, &name);
                    let mut want = BTreeSet::new();
                    for line in requested {
                        // A line without code: the next that has some.
                        let Some(&at) = lines.iter().find(|&&at| at >= line) else {
                            continue;
                        };
                        want.insert(at);
                        if let Some(file) = &file {
                            resolved.push(((file.clone(), line), at));
                        }
                    }
                    if everywhere && is_project_script(&name) {
                        want.extend(lines.iter().copied());
                    }
                    let had = applied.get(&i).cloned().unwrap_or_default();
                    if want != had {
                        for &line in had.difference(&want) {
                            ffi::lua_breakpoint(l, -1, line as c_int, 0);
                        }
                        for &line in want.difference(&had) {
                            ffi::lua_breakpoint(l, -1, line as c_int, 1);
                        }
                        applied.insert(i, want);
                    }
                }
                ffi::lua_settop(l, -3);
            }
        }
    }
    let mut st = shared.state();
    st.resolved.extend(resolved);
    names.sort();
    names.dedup();
    st.chunks = names;
    drop(st);
    with_session(main, |s| {
        s.applied = applied;
        s.lines = code;
        s.version = version;
        s.chunks = count;
        s.everywhere = everywhere;
    });
}

/// The lines with code of the function on top of the stack (and of the functions in it).
///
/// SAFETY: `l` valid, a Luau function on its top without breakpoints set: clearing them, as
/// asking does, changes nothing.
unsafe fn code_lines(l: *mut ffi::lua_State) -> Vec<u32> {
    let mut lines = Vec::new();
    let mut line = 1;
    loop {
        let at = unsafe { ffi::lua_breakpoint(l, -1, line, 0) };
        if at < line {
            return lines;
        }
        lines.push(at as u32);
        line = at + 1;
    }
}

/// The function running at `level`: its chunk's name and its line (none past the stack).
///
/// SAFETY: `l` a valid thread.
unsafe fn where_at(l: *mut ffi::lua_State, level: c_int) -> Option<(String, c_int)> {
    unsafe {
        let mut ar: ffi::lua_Debug = std::mem::zeroed();
        if ffi::lua_getinfo(l, level, c"sl".as_ptr(), &mut ar) == 0 {
            return None;
        }
        Some((chunk_name(&text(ar.source)), ar.currentline))
    }
}

/// A hook's body, never unwinding into the VM, and not stepped through itself.
fn hooked(f: impl FnOnce()) {
    if IN_HOOK.with(Cell::get) {
        return;
    }
    IN_HOOK.with(|h| h.set(true));
    let _ = catch_unwind(AssertUnwindSafe(f));
    IN_HOOK.with(|h| h.set(false));
}

unsafe extern "C-unwind" fn on_break(l: *mut ffi::lua_State, ar: *mut ffi::lua_Debug) {
    // SAFETY: the VM gives a valid thread and its record.
    let line = unsafe { (*ar).currentline };
    hooked(|| unsafe { breakpoint_hit(l, line) });
}

unsafe extern "C-unwind" fn on_step(l: *mut ffi::lua_State, ar: *mut ffi::lua_Debug) {
    // SAFETY: as above.
    let line = unsafe { (*ar).currentline };
    hooked(|| unsafe { stepped(l, line) });
}

/// SAFETY: in the VM's break hook.
unsafe fn breakpoint_hit(l: *mut ffi::lua_State, line: c_int) {
    let main = unsafe { ffi::lua_mainthread(l) };
    let Some((shared, positions)) = with_session(main, |s| (s.shared.clone(), s.positions)) else {
        return;
    };
    let here = if positions {
        unsafe { position(l) }
    } else {
        Position {
            thread: l as usize,
            call: 0,
            proto: 0,
            pc: 0,
        }
    };
    let Some((last, stepped_to)) = with_session(main, |s| {
        // Calls' records are few and reused; threads come and go.
        if s.last_hit.len() > 4096 {
            s.last_hit.clear();
        }
        (
            s.last_hit.insert((here.thread, here.call), (here, line)),
            s.stepped_to.take(),
        )
    }) else {
        return;
    };
    // The same line's next instruction (each has the breakpoint): hit already.
    if positions
        && let Some((last, at)) = last
        && at == line
        && last.thread == here.thread
        && last.call == here.call
        && last.proto == here.proto
        && here.pc > last.pc
    {
        return;
    }
    let depth = unsafe { ffi::lua_stackdepth(l) };
    // Single-stepped onto this very instruction: stopped there already.
    if stepped_to == Some((here, depth, line)) {
        return;
    }
    let Some((chunk, _)) = (unsafe { where_at(l, 0) }) else {
        return;
    };
    // Stepping: every line has a breakpoint, and this one may be where it stops.
    let step = with_session(main, |s| s.step.map(|st| (st, s.frame))).flatten();
    let stepped = step.is_some_and(|(st, frame)| {
        is_project_script(&chunk) && st.stops(l as usize, depth, line, frame)
    });
    let key = breakpoint_key(&chunk);
    let here: Vec<Breakpoint> = {
        let st = shared.state();
        if !st.attached {
            return;
        }
        st.breakpoints
            .iter()
            .filter(|(k, _)| ends_with_path(k, &key))
            .flat_map(|(k, list)| {
                list.iter()
                    .filter(|b| {
                        st.resolved
                            .get(&(k.clone(), b.line))
                            .copied()
                            .unwrap_or(b.line)
                            == line as u32
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    let mut stop = false;
    for b in here {
        if let Some(c) = b.condition.as_deref().filter(|c| !c.trim().is_empty()) {
            match unsafe { evaluate_raw(l, 0, c) } {
                Ok(true) => {}
                _ => continue,
            }
        }
        match b.log {
            Some(message) => {
                let out = unsafe { interpolate(l, &message) };
                shared.event(Event::Output(out));
            }
            None => stop = true,
        }
    }
    if stop || stepped {
        with_session(main, |s| s.step = None);
        let reason = if stop {
            StopReason::Breakpoint
        } else {
            StopReason::Step
        };
        unsafe { pause(l, reason, String::new()) };
    }
}

/// A pause asked for: the first line of a project's script the thread runs stops it.
///
/// SAFETY: in the VM's step hook.
unsafe fn stepped(l: *mut ffi::lua_State, line: c_int) {
    let main = unsafe { ffi::lua_mainthread(l) };
    let Some((pausing, positions)) = with_session(main, |s| (s.pausing, s.positions)) else {
        // A state stepping without a debugger any more.
        unsafe { ffi::lua_singlestep(l, 0) };
        return;
    };
    if !pausing {
        unsafe { ffi::lua_singlestep(l, 0) };
        return;
    }
    if line <= 0 {
        return;
    }
    // Only in the project's scripts: the engine's own Luau is stepped through.
    let Some((chunk, _)) = (unsafe { where_at(l, 0) }) else {
        return;
    };
    if !is_project_script(&chunk) {
        return;
    }
    let depth = unsafe { ffi::lua_stackdepth(l) };
    let here = if positions {
        unsafe { position(l) }
    } else {
        Position {
            thread: l as usize,
            call: 0,
            proto: 0,
            pc: 0,
        }
    };
    with_session(main, |s| {
        s.pausing = false;
        s.stepped_to = Some((here, depth, line));
        s.last_hit.insert((here.thread, here.call), (here, line));
    });
    unsafe {
        ffi::lua_singlestep(l, 0);
        if main != l {
            ffi::lua_singlestep(main, 0);
        }
        pause(l, StopReason::Pause, String::new());
    }
}

/// The scripts' callbacks run through this (`trap_of`) while debugged: an error stops the
/// game in its handler, before the stack unwinds, then goes on as it would have.
const TRAP: &str = r#"
local handler = ...
local wrapped = setmetatable({}, { __mode = "k" })
return function(f)
    local w = wrapped[f]
    if w == nil then
        w = function(...)
            local r = table.pack(xpcall(f, handler, ...))
            if r[1] then
                return table.unpack(r, 2, r.n)
            end
            error(r[2], 0)
        end
        wrapped[f] = w
    end
    return w
end
"#;

const TRAP_KEY: &str = "umbara.debug.trap";

/// Makes the function wrapping callbacks (`TRAP`).
fn make_trap(lua: &Lua) -> mlua::Result<()> {
    let handler = lua.create_function(|lua, message: mlua::Value| {
        let text = match &message {
            mlua::Value::String(s) => s.to_string_lossy(),
            other => other.to_string().unwrap_or_default(),
        };
        let l = lua.state();
        // SAFETY: the thread running the handler, its stack as the error left it.
        hooked(|| unsafe { error_raised(l, text) });
        Ok(message)
    })?;
    let trap: Function = lua
        .load(TRAP)
        .set_name("@umbara/debugger.luau")
        .call(handler)?;
    lua.set_named_registry_value(TRAP_KEY, trap)
}

/// The function wrapping a callback so that its errors stop the game (`TRAP`).
pub(crate) fn trap_of(lua: &Lua) -> Option<Function> {
    lua.named_registry_value::<Option<Function>>(TRAP_KEY)
        .ok()
        .flatten()
}

/// SAFETY: in an error's handler, on the thread it was raised in.
unsafe fn error_raised(l: *mut ffi::lua_State, message: String) {
    let main = unsafe { ffi::lua_mainthread(l) };

    let Some(shared) = with_session(main, |s| s.shared.clone()) else {
        return;
    };
    {
        let st = shared.state();
        if !st.attached || !st.break_on_errors {
            return;
        }
    }
    // Raised in (or under) a script of the project's: the innermost Lua function's.
    let mut level = 0;
    let mut in_script = false;
    while let Some((chunk, line)) = unsafe { where_at(l, level) } {
        if line > 0 {
            in_script = is_project_script(&chunk);
            break;
        }
        level += 1;
    }
    if !in_script {
        return;
    }
    unsafe { pause(l, StopReason::Error, message) };
}

/// What the client's variables are, while stopped: their references are these' places + 1.
enum Container {
    Locals(c_int),
    Upvalues(c_int),
    /// A value pinned in the registry (a table), and the frame it came from.
    Value(c_int, c_int),
}

struct Containers {
    l: *mut ffi::lua_State,
    list: Vec<Container>,
}

impl Containers {
    fn add(&mut self, c: Container) -> u32 {
        self.list.push(c);
        self.list.len() as u32
    }

    fn get(&self, reference: u32) -> Option<&Container> {
        self.list.get((reference as usize).checked_sub(1)?)
    }

    /// The value at `idx` pinned, its reference (0: nothing in it to list).
    ///
    /// SAFETY: `idx` valid on the state.
    unsafe fn pin(&mut self, idx: c_int, level: c_int) -> u32 {
        unsafe {
            if ffi::lua_type(self.l, idx) != ffi::LUA_TTABLE {
                return 0;
            }
            let r = ffi::lua_ref(self.l, idx);
            self.add(Container::Value(r, level))
        }
    }
}

impl Drop for Containers {
    fn drop(&mut self) {
        for c in &self.list {
            if let Container::Value(r, _) = c {
                // SAFETY: refs made on this state, which is still alive (stopped).
                unsafe { ffi::lua_unref(self.l, *r) };
            }
        }
    }
}

/// Stopped: the client told, then its questions answered until it says to go on.
///
/// SAFETY: in a VM hook on `l`.
unsafe fn pause(l: *mut ffi::lua_State, reason: StopReason, text: String) {
    let main = unsafe { ffi::lua_mainthread(l) };
    let Some((shared, deadline, budget)) =
        with_session(main, |s| (s.shared.clone(), s.deadline.clone(), s.budget))
    else {
        return;
    };
    {
        let mut st = shared.state();
        if !st.attached {
            return;
        }
        st.paused = true;
        st.pause = false;
    }
    let rx = shared.commands.lock().unwrap_or_else(|e| e.into_inner());
    // Asked before this stop: not for it.
    while rx.try_recv().is_ok() {}
    shared.event(Event::Stopped { reason, text });
    let mut containers = Containers {
        l,
        list: Vec::new(),
    };
    let how = loop {
        // No time limit while stopped (what the client runs included).
        *deadline.borrow_mut() = Instant::now() + Duration::from_secs(3600);
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Command::Resume(how)) => break how,
            Ok(Command::Stack(tx)) => {
                let _ = tx.send(unsafe { stack(l) });
            }
            Ok(Command::Scopes(frame, tx)) => {
                let _ = tx.send(unsafe { scopes(l, frame as c_int, &mut containers) });
            }
            Ok(Command::Variables(r, tx)) => {
                let _ = tx.send(unsafe { variables(r, &mut containers) });
            }
            Ok(Command::Evaluate(e, frame, tx)) => {
                let level = match frame {
                    Some(f) => f as c_int,
                    None => unsafe { innermost_script(l) },
                };
                let _ = tx.send(unsafe { evaluate(l, level, &e, &mut containers) });
            }
            Ok(Command::SetVariable(r, name, value, tx)) => {
                let _ = tx.send(unsafe { set_variable(r, &name, &value, &mut containers) });
            }
            Err(RecvTimeoutError::Timeout) => {
                if !shared.state().attached {
                    break Resume::Continue;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break Resume::Continue,
        }
    };
    drop(containers);
    drop(rx);
    shared.state().paused = false;
    let frame = with_session(main, |s| s.frame).unwrap_or(0);
    let step = match how {
        Resume::Continue => None,
        how => Some(Step {
            how,
            thread: l as usize,
            depth: unsafe { ffi::lua_stackdepth(l) },
            line: unsafe { where_at(l, 0) }.map_or(-1, |(_, line)| line),
            frame,
        }),
    };
    with_session(main, |s| s.step = step);
    // Breakpoints changed while stopped set before going on, and stepping's everywhere.
    unsafe { apply_breakpoints(main, l) };
    *deadline.borrow_mut() = Instant::now() + budget;
    shared.event(Event::Continued);
}

/// The innermost frame running Luau (one of the engine's own may be on top: an error's
/// handler).
///
/// SAFETY: `l` stopped in a hook.
unsafe fn innermost_script(l: *mut ffi::lua_State) -> c_int {
    let mut level = 0;
    while let Some((_, line)) = unsafe { where_at(l, level) } {
        if line > 0 {
            return level;
        }
        level += 1;
    }
    0
}

/// SAFETY: `l` stopped in a hook.
unsafe fn stack(l: *mut ffi::lua_State) -> Vec<Frame> {
    let mut frames = Vec::new();
    for level in 0..256 {
        let mut ar: ffi::lua_Debug = unsafe { std::mem::zeroed() };
        if unsafe { ffi::lua_getinfo(l, level, c"sln".as_ptr(), &mut ar) } == 0 {
            break;
        }
        let chunk = chunk_name(&unsafe { text(ar.source) });
        let name = unsafe { text(ar.name) };
        let lua_code = ar.currentline > 0;
        frames.push(Frame {
            id: level as usize,
            name: match (name.is_empty(), lua_code) {
                (false, _) => name,
                (true, true) => "(main chunk)".into(),
                (true, false) => "(engine)".into(),
            },
            chunk: (lua_code && is_project_script(&chunk)).then_some(chunk),
            line: ar.currentline.max(0) as u32,
        });
    }
    frames
}

/// SAFETY: `l` stopped in a hook.
unsafe fn scopes(l: *mut ffi::lua_State, level: c_int, c: &mut Containers) -> Vec<Scope> {
    let mut ar: ffi::lua_Debug = unsafe { std::mem::zeroed() };
    if unsafe { ffi::lua_getinfo(l, level, c"u".as_ptr(), &mut ar) } == 0 {
        return Vec::new();
    }
    let mut out = vec![Scope {
        name: "Locals".into(),
        reference: c.add(Container::Locals(level)),
    }];
    if ar.nupvals > 0 {
        out.push(Scope {
            name: "Upvalues".into(),
            reference: c.add(Container::Upvalues(level)),
        });
    }
    out
}

/// A frame's locals (those in scope at its line), each with its index for `lua_getlocal`:
/// pushed on the stack in turn for `each`.
///
/// SAFETY: `l` stopped in a hook.
unsafe fn each_local(l: *mut ffi::lua_State, level: c_int, mut each: impl FnMut(c_int, String)) {
    for n in 1..=255 {
        let _top = unsafe { Top::new(l) };
        unsafe { ffi::lua_checkstack(l, 4) };
        let name = unsafe { ffi::lua_getlocal(l, level, n) };
        if name.is_null() {
            break;
        }
        let name = unsafe { text(name) };
        // The compiler's own temporaries.
        if name.starts_with('(') {
            continue;
        }
        each(n, name);
    }
}

/// A frame's function's upvalues, each pushed in turn (the function under it).
///
/// SAFETY: `l` stopped in a hook.
unsafe fn each_upvalue(l: *mut ffi::lua_State, level: c_int, mut each: impl FnMut(c_int, String)) {
    let _top = unsafe { Top::new(l) };
    let mut ar: ffi::lua_Debug = unsafe { std::mem::zeroed() };
    unsafe { ffi::lua_checkstack(l, 4) };
    if unsafe { ffi::lua_getinfo(l, level, c"f".as_ptr(), &mut ar) } == 0 {
        return;
    }
    let f = unsafe { ffi::lua_gettop(l) };
    for n in 1..=255 {
        let _inner = unsafe { Top::new(l) };
        let name = unsafe { ffi::lua_getupvalue(l, f, n) };
        if name.is_null() {
            break;
        }
        let name = unsafe { text(name) };
        each(
            n,
            if name.is_empty() {
                format!("upvalue {n}")
            } else {
                name
            },
        );
    }
}

/// SAFETY: `c.l` stopped in a hook.
unsafe fn variables(reference: u32, c: &mut Containers) -> Vec<Variable> {
    let l = c.l;
    let mut out = Vec::new();
    match c.get(reference) {
        Some(&Container::Locals(level)) => {
            let mut found = Vec::new();
            unsafe {
                each_local(l, level, |_, name| {
                    found.push((name, ffi::lua_ref(l, -1)));
                })
            };
            for (name, r) in found {
                out.push(unsafe { describe_ref(c, name, r, level) });
            }
        }
        Some(&Container::Upvalues(level)) => {
            let mut found = Vec::new();
            unsafe {
                each_upvalue(l, level, |_, name| {
                    found.push((name, ffi::lua_ref(l, -1)));
                })
            };
            for (name, r) in found {
                out.push(unsafe { describe_ref(c, name, r, level) });
            }
        }
        Some(&Container::Value(r, level)) => unsafe {
            let _top = Top::new(l);
            ffi::lua_checkstack(l, 8);
            ffi::lua_rawgeti(l, ffi::LUA_REGISTRYINDEX, r as ffi::lua_Integer);
            let t = ffi::lua_gettop(l);
            let mut fields = Vec::new();
            ffi::lua_pushnil(l);
            while ffi::lua_next(l, t) != 0 && fields.len() < 1000 {
                // Key at -2, value at -1.
                let (order, name) = key_name(l, -2);
                fields.push((order, name, ffi::lua_ref(l, -1)));
                ffi::lua_settop(l, -2);
            }
            fields.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            for (_, name, r) in fields {
                out.push(describe_ref(c, name, r, level));
            }
        },
        None => {}
    }
    out
}

/// How a table's key is shown, and where it sorts (numbers first, in order).
///
/// SAFETY: `idx` valid on `l`.
unsafe fn key_name(l: *mut ffi::lua_State, idx: c_int) -> ((u8, f64, String), String) {
    unsafe {
        match ffi::lua_type(l, idx) {
            ffi::LUA_TNUMBER => {
                let n = ffi::lua_tonumber(l, idx);
                ((0, n, String::new()), format!("[{}]", number(n)))
            }
            ffi::LUA_TSTRING => {
                let s = text(ffi::lua_tostring(l, idx));
                ((1, 0.0, s.clone()), s)
            }
            _ => {
                let s = format!("[{}]", show(l, idx));
                ((2, 0.0, s.clone()), s)
            }
        }
    }
}

fn number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

/// A value pinned by `lua_ref` described, then let go of (a table's kept pinned for its
/// fields).
///
/// SAFETY: `c.l` stopped in a hook; `r` a ref on it.
unsafe fn describe_ref(c: &mut Containers, name: String, r: c_int, level: c_int) -> Variable {
    let l = c.l;
    unsafe {
        let _top = Top::new(l);
        ffi::lua_checkstack(l, 4);
        ffi::lua_rawgeti(l, ffi::LUA_REGISTRYINDEX, r as ffi::lua_Integer);
        ffi::lua_unref(l, r);
        describe(c, name, -1, level)
    }
}

/// The value at `idx`.
///
/// SAFETY: `c.l` stopped in a hook; `idx` valid on it.
unsafe fn describe(c: &mut Containers, name: String, idx: c_int, level: c_int) -> Variable {
    let l = c.l;
    unsafe {
        let idx = if idx < 0 {
            ffi::lua_gettop(l) + idx + 1
        } else {
            idx
        };
        let t = ffi::lua_type(l, idx);
        let kind = text(ffi::lua_typename(l, t));
        let value = match t {
            ffi::LUA_TSTRING => format!("{:?}", text(ffi::lua_tostring(l, idx))),
            ffi::LUA_TTABLE => {
                let shown = show(l, idx);
                let n = count(l, idx);
                if shown.starts_with("table: ") {
                    format!("{{…}} ({n})")
                } else {
                    shown
                }
            }
            _ => show(l, idx),
        };
        let reference = c.pin(idx, level);
        Variable {
            name,
            value,
            kind,
            reference,
        }
    }
}

/// A table's fields (up to a thousand).
///
/// SAFETY: `idx` an absolute index of a table on `l`.
unsafe fn count(l: *mut ffi::lua_State, idx: c_int) -> usize {
    unsafe {
        let _top = Top::new(l);
        ffi::lua_checkstack(l, 4);
        let mut n = 0;
        ffi::lua_pushnil(l);
        while ffi::lua_next(l, idx) != 0 && n < 1000 {
            n += 1;
            ffi::lua_settop(l, -2);
        }
        n
    }
}

/// A value as `tostring` gives it (a vector's numbers, an entity's name…), in a protected
/// call: its `__tostring` may fail.
///
/// SAFETY: `idx` valid on `l`.
unsafe fn show(l: *mut ffi::lua_State, idx: c_int) -> String {
    unsafe {
        let idx = if idx < 0 {
            ffi::lua_gettop(l) + idx + 1
        } else {
            idx
        };
        match ffi::lua_type(l, idx) {
            ffi::LUA_TNIL => return "nil".into(),
            ffi::LUA_TBOOLEAN => return (ffi::lua_toboolean(l, idx) != 0).to_string(),
            ffi::LUA_TNUMBER => return number(ffi::lua_tonumber(l, idx)),
            _ => {}
        }
        let _top = Top::new(l);
        ffi::lua_checkstack(l, 4);
        ffi::lua_getfield(l, ffi::LUA_GLOBALSINDEX, c"tostring".as_ptr());
        ffi::lua_pushvalue(l, idx);
        if ffi::lua_pcall(l, 1, 1, 0) == 0 && ffi::lua_type(l, -1) == ffi::LUA_TSTRING {
            text(ffi::lua_tostring(l, -1))
        } else {
            text(ffi::lua_typename(l, ffi::lua_type(l, idx)))
        }
    }
}

/// Pushes a table for an expression's globals: the frame's locals and upvalues, then its
/// function's environment (`__index`). Its index.
///
/// SAFETY: `l` stopped in a hook.
unsafe fn frame_env(l: *mut ffi::lua_State, level: c_int) -> c_int {
    unsafe {
        ffi::lua_checkstack(l, 8);
        ffi::lua_createtable(l, 0, 8);
        let env = ffi::lua_gettop(l);
        // Upvalues first: a local of the same name hides one.
        each_upvalue(l, level, |_, name| {
            if let Ok(k) = CString::new(name) {
                ffi::lua_pushvalue(l, -1);
                ffi::lua_setfield(l, env, k.as_ptr());
            }
        });
        each_local(l, level, |_, name| {
            if let Ok(k) = CString::new(name) {
                ffi::lua_pushvalue(l, -1);
                ffi::lua_setfield(l, env, k.as_ptr());
            }
        });
        // Then the function's globals.
        ffi::lua_createtable(l, 0, 1);
        let mut ar: ffi::lua_Debug = std::mem::zeroed();
        if ffi::lua_getinfo(l, level, c"f".as_ptr(), &mut ar) != 0 {
            ffi::lua_getfenv(l, -1);
            ffi::lua_remove(l, -2);
        } else {
            ffi::lua_pushvalue(l, ffi::LUA_GLOBALSINDEX);
        }
        ffi::lua_setfield(l, -2, c"__index".as_ptr());
        ffi::lua_setmetatable(l, env);
        env
    }
}

/// Compiles and runs `code` in the frame's environment, its first result left on the stack
/// (or its error's message given).
///
/// SAFETY: `l` stopped in a hook.
unsafe fn run(l: *mut ffi::lua_State, level: c_int, code: &str) -> Result<(), String> {
    unsafe {
        let env = frame_env(l, level);
        // An expression; else a statement.
        let mut bytecode = ffi::luau_compile(
            format!("return {code}").as_bytes(),
            ffi::lua_CompileOptions::default(),
        );
        if bytecode.first() == Some(&0) {
            bytecode = ffi::luau_compile(code.as_bytes(), ffi::lua_CompileOptions::default());
        }
        if bytecode.first() == Some(&0) {
            let message = String::from_utf8_lossy(&bytecode[1..]).into_owned();
            return Err(message.trim_start_matches(":1: ").to_owned());
        }
        let ok = ffi::luau_load(
            l,
            c"=(debugger)".as_ptr(),
            bytecode.as_ptr().cast(),
            bytecode.len(),
            env,
        ) == 0;
        if !ok || ffi::lua_pcall(l, 0, 1, 0) != 0 {
            let message = text(ffi::lua_tostring(l, -1));
            return Err(message
                .strip_prefix("(debugger):1: ")
                .unwrap_or(&message)
                .to_owned());
        }
        Ok(())
    }
}

/// SAFETY: `l` stopped in a hook.
unsafe fn evaluate(
    l: *mut ffi::lua_State,
    level: c_int,
    code: &str,
    c: &mut Containers,
) -> Result<Variable, String> {
    unsafe {
        let _top = Top::new(l);
        run(l, level, code)?;
        Ok(describe(c, code.to_owned(), -1, level))
    }
}

/// Whether an expression is true (a breakpoint's condition).
///
/// SAFETY: `l` stopped in a hook.
unsafe fn evaluate_raw(l: *mut ffi::lua_State, level: c_int, code: &str) -> Result<bool, String> {
    unsafe {
        let _top = Top::new(l);
        run(l, level, code)?;
        Ok(ffi::lua_toboolean(l, -1) != 0)
    }
}

/// A logpoint's message, its `{expressions}` worked out.
///
/// SAFETY: `l` stopped in a hook.
unsafe fn interpolate(l: *mut ffi::lua_State, message: &str) -> String {
    let mut out = String::new();
    let mut rest = message;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        let expr = &rest[open + 1..open + close];
        let shown = unsafe {
            let _top = Top::new(l);
            match run(l, 0, expr) {
                Ok(()) => match ffi::lua_type(l, -1) {
                    ffi::LUA_TSTRING => text(ffi::lua_tostring(l, -1)),
                    _ => show(l, -1),
                },
                Err(e) => format!("<{e}>"),
            }
        };
        out.push_str(&shown);
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    out
}

/// SAFETY: `c.l` stopped in a hook.
unsafe fn set_variable(
    reference: u32,
    name: &str,
    value: &str,
    c: &mut Containers,
) -> Result<Variable, String> {
    let l = c.l;
    let (level, target) = match c.get(reference) {
        Some(&Container::Locals(level)) => (level, Target::Local(level)),
        Some(&Container::Upvalues(level)) => (level, Target::Upvalue(level)),
        Some(&Container::Value(r, level)) => (level, Target::Field(r)),
        None => return Err("no such variable".into()),
    };
    unsafe {
        let _top = Top::new(l);
        run(l, level, value)?;
        let v = ffi::lua_gettop(l);
        let set = match target {
            Target::Local(level) => {
                let mut n = None;
                each_local(l, level, |i, local| {
                    if local == name {
                        n = Some(i);
                    }
                });
                n.is_some_and(|n| {
                    ffi::lua_pushvalue(l, v);
                    !ffi::lua_setlocal(l, level, n).is_null()
                })
            }
            Target::Upvalue(level) => {
                let mut n = None;
                each_upvalue(l, level, |i, up| {
                    if up == name {
                        n = Some(i);
                    }
                });
                let mut ar: ffi::lua_Debug = std::mem::zeroed();
                n.is_some_and(|n| {
                    if ffi::lua_getinfo(l, level, c"f".as_ptr(), &mut ar) == 0 {
                        return false;
                    }
                    let f = ffi::lua_gettop(l);
                    ffi::lua_pushvalue(l, v);
                    !ffi::lua_setupvalue(l, f, n).is_null()
                })
            }
            Target::Field(r) => {
                ffi::lua_rawgeti(l, ffi::LUA_REGISTRYINDEX, r as ffi::lua_Integer);
                let t = ffi::lua_gettop(l);
                // `[3]` is a number's key; anything else, a string's.
                match name
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    Some(n) => ffi::lua_pushnumber(l, n),
                    None => {
                        let k = CString::new(name).map_err(|e| e.to_string())?;
                        ffi::lua_pushstring(l, k.as_ptr());
                    }
                }
                ffi::lua_pushvalue(l, v);
                ffi::lua_rawset(l, t);
                true
            }
        };
        if !set {
            return Err(format!("couldn't set {name}"));
        }
        Ok(describe(c, name.to_owned(), v, level))
    }
}

enum Target {
    Local(c_int),
    Upvalue(c_int),
    Field(c_int),
}
