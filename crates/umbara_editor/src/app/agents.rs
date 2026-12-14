//! What agents connected to the editor (see [`crate::agent_server`]) can do, run on the
//! editor's thread between frames: read its state, play the game, run Luau in it, read the
//! profiler, take screenshots, change the open scene as an undoable action.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use umbara_assets::import::ModelData;
use umbara_scene::components::EntityId;
use umbara_scene::prefab::Prefab;
use umbara_scene::{Entity, Scene};

use super::{App, Center};
use crate::agent_server::{AgentServer, Call, Content, Reply};
use crate::console::Console;
use crate::profiler::PlaySession;
use crate::scene_edit::{self, EditSource};

/// The agent server and what goes with it.
#[derive(Default)]
pub(super) struct Agents {
    server: Option<AgentServer>,
    /// The session's token: made the first time the server starts, kept while the editor
    /// runs (a new port doesn't change it).
    token: String,
    /// Why the server couldn't start on the port the preferences name (not tried again until
    /// they name another, or it's turned off and on).
    failed: Option<(u16, String)>,
    /// Play calls answered after the game's frame: the call, and the console as it was when
    /// it came.
    after_frame: Vec<(Call, u64)>,
    /// The interface's pixels per point, as of the last frame (the views' sizes in pixels).
    ppp: f32,
}

impl App {
    /// Once a frame, first thing: the server started or stopped as the preferences say, and
    /// the calls that came answered (some after the game's frame: see
    /// [`App::answer_agents_after_frame`]).
    pub(super) fn serve_agents(&mut self, ctx: &egui::Context) {
        let want = self.prefs.agent_server;
        let port = self.prefs.agent_port;
        self.agents.ppp = ctx.pixels_per_point();
        if self.playing.is_none() {
            self.profiler.for_agents = false;
        }
        if std::mem::take(&mut self.prefs_window.new_agent_token) {
            self.agents.token = crate::agent_server::new_token();
            // The server goes on listening where it is, answering only the new token (let go
            // of, the port could still be held as it's taken again).
            if let Some(server) = &self.agents.server {
                server.set_token(&self.agents.token);
            }
        }
        let running = self.agents.server.as_ref().map(AgentServer::port);
        // Port 0 (the tests'): whichever was free.
        let right_port = |p: u16| port == 0 || p == port;
        if !want {
            self.agents.server = None;
            self.agents.failed = None;
        } else if running.is_none_or(|p| !right_port(p))
            && self.agents.failed.as_ref().is_none_or(|(p, _)| *p != port)
        {
            self.agents.server = None;
            if self.agents.token.is_empty() {
                self.agents.token = crate::agent_server::new_token();
            }
            match AgentServer::start(port, &self.agents.token, Some(ctx.clone())) {
                Ok(server) => {
                    self.console
                        .info(format!("AI agents can connect at {}", server.url()));
                    self.agents.server = Some(server);
                    self.agents.failed = None;
                }
                Err(e) => {
                    self.console
                        .warn(format!("The AI agent server couldn't start: {e}"));
                    self.agents.failed = Some((port, e));
                }
            }
        }
        self.prefs_window.agents = crate::preferences::AgentsShown {
            url: self.agents.server.as_ref().map(AgentServer::url),
            command: self.agents.server.as_ref().map(AgentServer::claude_command),
            token: self.agents.token.clone(),
            error: self.agents.failed.as_ref().map(|(_, e)| e.clone()),
        };
        let calls = self
            .agents
            .server
            .as_ref()
            .map(AgentServer::take_calls)
            .unwrap_or_default();
        for call in calls {
            self.agent_call(call);
        }
    }

    /// Where agents connect and the token they need, while the server runs.
    pub fn agent_server(&self) -> Option<(String, String)> {
        let s = self.agents.server.as_ref()?;
        Some((s.url(), s.token()))
    }

    /// Asks for another token for agents, as Preferences > New Token does (made at the next
    /// frame).
    pub fn new_agent_token(&mut self) {
        self.prefs_window.new_agent_token = true;
    }

    /// Lets agents connect (or not), on `port` (0: a free one), as Preferences does.
    pub fn allow_agents(&mut self, on: bool, port: u16) {
        self.prefs.agent_server = on;
        self.prefs.agent_port = port;
    }

    /// Runs a tool call, as one that came over the server would be (the tests' way in); its
    /// answer comes to `call`'s receiver, after the game's frame for `play`.
    pub fn agent_call(&mut self, call: Call) {
        let _s = umbara_assets::profile::scope("Editor: Agents");
        let reply = match call.tool.as_str() {
            "editor_state" => {
                let n = call.int("console_lines", 20, 0..=500) as usize;
                Reply::text(self.agent_state(n))
            }
            "profiler" => Reply::text(self.agent_profiler(call.int("frames", 5, 1..=20) as usize)),
            "play" => {
                let action = call.str("action").unwrap_or_default().to_owned();
                let serial = self.console.serial();
                match self.agent_play(&action) {
                    // Answered once the game has run its frame.
                    Ok(true) => {
                        self.agents.after_frame.push((call, serial));
                        return;
                    }
                    Ok(false) => Reply::text(self.play_report(serial)),
                    Err(e) => Reply::error(e),
                }
            }
            "eval_luau" => match call.str("code") {
                Some(code) => {
                    let code = code.to_owned();
                    self.agent_eval(&code)
                }
                None => Reply::error("no code"),
            },
            "edit" => match call.str("lines") {
                Some(lines) => {
                    let (lines, label) = (lines.to_owned(), call.str("label").map(str::to_owned));
                    match self.agent_edit(&lines, label.as_deref()) {
                        Ok(said) => Reply::text(said),
                        Err(e) => Reply::error(e),
                    }
                }
                None => Reply::error("no lines"),
            },
            "screenshot" => {
                let view = call.str("view").map(str::to_owned);
                let w = call.args.get("width").and_then(Value::as_u64);
                let h = call.args.get("height").and_then(Value::as_u64);
                let size = w
                    .zip(h)
                    .map(|(w, h)| [w.clamp(16, 4096) as u32, h.clamp(16, 4096) as u32]);
                match self.agent_screenshot(view.as_deref(), size) {
                    Ok((png, w, h, which)) => Reply {
                        content: vec![
                            Content::Png(png),
                            Content::Text(format!("The {which} view, {w}x{h}")),
                        ],
                        is_error: false,
                    },
                    Err(e) => Reply::error(e),
                }
            }
            other => Reply::error(format!("no tool {other:?}")),
        };
        call.answer(reply);
    }

    /// After the game's frame: the play calls waiting for it answered.
    pub(super) fn answer_agents_after_frame(&mut self) {
        for (call, serial) in std::mem::take(&mut self.agents.after_frame) {
            let report = self.play_report(serial);
            call.answer(Reply::text(report));
        }
        // The game's frames recorded for agents while it runs (see `Profiler::for_agents`).
        self.profiler.for_agents =
            self.agents.server.is_some() && self.playing.as_ref().is_some_and(|p| !p.paused);
    }

    /// What the editor is in: editing, playing, paused, opening.
    fn agent_mode(&self) -> &'static str {
        match &self.playing {
            _ if self.loading.is_some() => "loading",
            None => "editing",
            Some(p) if p.paused => "paused",
            Some(_) => "playing",
        }
    }

    /// `editor_state`, as JSON.
    fn agent_state(&self, console_lines: usize) -> String {
        let project = self
            .project
            .as_ref()
            .map(|p| json!({"name": p.name, "root": p.root.display().to_string()}));
        let scene_file = self.scene_path.as_ref().map(|p| self.rel(p));
        let selection: Vec<Value> = self
            .selection
            .as_slice()
            .iter()
            .filter(|&&e| self.scene.contains(e))
            .map(|&e| {
                json!({
                    "name": self.scene.name(e),
                    "id": self.scene.id(e).0,
                    "path": entity_path(&self.scene, e),
                })
            })
            .collect();
        let undo: Vec<&str> = self
            .history
            .undo_actions()
            .rev()
            .take(5)
            .map(|a| a.label.as_str())
            .collect();
        let redo: Vec<&str> = self
            .history
            .redo_actions()
            .take(5)
            .map(|a| a.label.as_str())
            .collect();
        let entries = self.console.entries();
        let console: Vec<String> = entries[entries.len().saturating_sub(console_lines)..]
            .iter()
            .map(|e| format!("[{}] {}", Console::level_name(e.level), e.text))
            .collect();
        let state = json!({
            "project": project,
            "scene": {
                "name": self.scene.name,
                "file": scene_file,
                "unsaved_changes": self.project.is_some() && self.dirty(),
                "entities": self.scene.walk().len(),
            },
            "mode": self.agent_mode(),
            "view": match self.center {
                Center::Scene => "scene",
                Center::Game => "game",
                Center::Animator => "animator",
                Center::Packages => "packages",
            },
            "selection": selection,
            "undo": undo,
            "redo": redo,
            "console": console,
        });
        serde_json::to_string_pretty(&state).unwrap_or_default()
    }

    /// A path as the project names it (`Assets/Scenes/Main.uscene`).
    fn rel(&self, p: &Path) -> String {
        let root = self.project.as_ref().map(|p| p.root.as_path());
        root.and_then(|r| p.strip_prefix(r).ok())
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// `play`: does it, and says whether to answer after the game's frame.
    fn agent_play(&mut self, action: &str) -> Result<bool, String> {
        let can_play = || -> Result<(), String> {
            if self.project.is_none() {
                return Err("no project is open".to_owned());
            }
            if self.loading.is_some() {
                return Err("the editor is opening a scene: try again in a moment".to_owned());
            }
            Ok(())
        };
        match action {
            "play" => {
                can_play()?;
                match &mut self.playing {
                    Some(p) => p.paused = false,
                    None => {
                        self.play();
                        self.profiler.session = PlaySession::default();
                    }
                }
                Ok(true)
            }
            "pause" => match &mut self.playing {
                Some(p) => {
                    p.paused = true;
                    Ok(false)
                }
                None => Err("the game isn't playing".to_owned()),
            },
            "step" => {
                can_play()?;
                if self.playing.is_none() {
                    self.profiler.session = PlaySession::default();
                }
                self.step();
                // Started paused: its first frame runs as a step.
                if let Some(p) = &mut self.playing {
                    p.step = true;
                }
                Ok(true)
            }
            "stop" => {
                if self.playing.is_none() {
                    return Err("the game isn't playing".to_owned());
                }
                self.stop();
                Ok(false)
            }
            other => Err(format!("{other:?} isn't play, pause, step or stop")),
        }
    }

    /// The state after a play call, and what the console said since it came.
    fn play_report(&self, serial: u64) -> String {
        let mut out = format!("The editor is {}.", self.agent_mode());
        if let Some(rt) = self.playing.as_ref().and_then(|p| p.runtime.as_ref()) {
            out.push_str(&format!(
                " Game time {:.3} s, {} script instances running.",
                rt.time(),
                rt.instance_count()
            ));
        }
        let said = self.console.since(serial);
        if !said.is_empty() {
            out.push_str("\nConsole:");
            for e in said.iter().rev().take(50).rev() {
                out.push_str(&format!("\n[{}] {}", Console::level_name(e.level), e.text));
            }
        }
        out
    }

    /// `eval_luau`.
    fn agent_eval(&mut self, code: &str) -> Reply {
        let serial = self.console.serial();
        let Some(rt) = self.playing.as_mut().and_then(|p| p.runtime.as_mut()) else {
            return Reply::error(if self.playing.is_some() {
                "the game's scripts aren't running (see the console)"
            } else {
                "the game isn't playing: start it with play"
            });
        };
        let result = rt.eval(&mut self.scene, code);
        self.drain_script_logs();
        let printed: Vec<String> = self
            .console
            .since(serial)
            .iter()
            .map(|e| format!("[{}] {}", Console::level_name(e.level), e.text))
            .collect();
        let with_log = |mut text: String| {
            if !printed.is_empty() {
                text.push_str("\nConsole:\n");
                text.push_str(&printed.join("\n"));
            }
            text
        };
        match result {
            Ok(v) => Reply::text(with_log(v)),
            Err(e) => Reply::error(with_log(e)),
        }
    }

    /// `profiler`: the Play session's slowest frames and where their time went.
    fn agent_profiler(&self, n: usize) -> String {
        let s = &self.profiler.session;
        if s.frames == 0 {
            return "No frames recorded yet: they are while the game runs (play). The session \
                    starts again with each Play."
                .to_owned();
        }
        let mut out = format!(
            "Play session ({}): {} frames, {:.2} ms a frame at work on average (the frame \
             rate limit's wait left out).\nThe {} slowest:\n",
            self.agent_mode(),
            s.frames,
            s.busy_ms / s.frames as f64,
            n.min(s.slowest.len()),
        );
        let gpu = |ms: Option<f32>| ms.map_or_else(|| "-".to_owned(), |m| format!("{m:.2} ms"));
        for (i, r) in s.slowest.iter().take(n) {
            out.push_str(&format!(
                "  frame {i}: {:.2} ms at work ({:.2} ms whole); GPU: Scene view {}, Game view {}\n",
                PlaySession::busy(r),
                r.cpu.ms,
                gpu(r.scene.ms),
                gpu(r.game.ms),
            ));
            for sc in r
                .cpu
                .scopes
                .iter()
                .filter(|sc| sc.depth <= 3 && sc.ms >= 0.05)
            {
                out.push_str(&format!(
                    "    {:indent$}{:.2} ms  {}\n",
                    "",
                    sc.ms,
                    sc.name,
                    indent = usize::from(sc.depth) * 2
                ));
            }
            for (name, ms) in &r.game.passes {
                if *ms >= 0.05 {
                    out.push_str(&format!("    GPU {ms:.2} ms  {name}\n"));
                }
            }
        }
        out.push_str(&format!("The last {} frames, averaged:\n", s.last.len()));
        out.push_str(&umbara_assets::profile::summary(
            s.last.iter().map(|r| &r.cpu),
            "Editor & Other",
        ));
        out
    }

    /// `edit`: the lines applied to the open scene as one action of the history.
    fn agent_edit(&mut self, lines: &str, label: Option<&str>) -> Result<String, String> {
        if self.project.is_none() {
            return Err("no project is open".to_owned());
        }
        if self.loading.is_some() {
            return Err("the editor is opening a scene: try again in a moment".to_owned());
        }
        if self.playing.is_some() {
            return Err(
                "the game is playing: what changes now is lost on Stop (play stop \
                        first; eval_luau changes the game)"
                    .to_owned(),
            );
        }
        self.end_animation_preview();
        let selected = self.selected_ids();
        // The user's edit under way is an action of its own, before this one.
        self.history.commit(&self.scene, &selected);
        let before = self.scene.to_data();
        let before_ids: HashSet<EntityId> = self
            .scene
            .walk()
            .iter()
            .map(|&e| self.scene.id(e))
            .collect();
        for e in self.scene.walk() {
            self.history.touch(&self.scene, e);
        }
        self.history.touch_settings(&self.scene);
        let name = self.scene.name.clone();
        // The scene out of the editor while the lines change it: they ask the editor for
        // assets and prefabs.
        let mut scene = std::mem::replace(&mut self.scene, Scene::new(&name));
        let said = scene_edit::apply_lines(
            self,
            &mut scene,
            ".",
            &name,
            lines,
            &scene_edit::no_file_ops,
        );
        let said = match said {
            Ok(said) => said,
            Err(e) => {
                // Nothing changes: the scene as it was.
                self.scene = scene;
                self.replace_scene(Scene::from_data(name, &before), &selected);
                self.history.discard();
                return Err(format!("{e} (nothing changed)"));
            }
        };
        if said.is_empty() {
            self.scene = scene;
            self.history.discard();
            return Err("no lines to apply".to_owned());
        }
        for e in scene.walk() {
            if !before_ids.contains(&scene.id(e)) {
                self.history.created(&scene, e);
            }
        }
        self.scene = scene;
        // What it changed in prefab instances: kept when their prefab changes.
        self.update_all_overrides();
        let label = label
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map_or_else(|| edit_label(lines, said.len()), str::to_owned);
        let label = format!("Agente: {label}");
        self.history.label(label.clone());
        self.history.commit(&self.scene, &selected);
        self.selection.retain_alive(&self.scene);
        let mut out = said.join("\n");
        out.push_str(&format!(
            "\nOne action in the editor's history, \"{label}\" (Ctrl+Z undoes it). The scene \
             isn't saved."
        ));
        Ok(out)
    }

    /// `screenshot`: a PNG of the Scene or Game view, its size, and which.
    fn agent_screenshot(
        &mut self,
        view: Option<&str>,
        size: Option<[u32; 2]>,
    ) -> Result<(Vec<u8>, u32, u32, &'static str), String> {
        if self.project.is_none() {
            return Err("no project is open".to_owned());
        }
        let game = match view {
            Some("game") => true,
            Some("scene") => false,
            None => self.playing.is_some(),
            Some(other) => return Err(format!("{other:?} isn't scene or game")),
        };
        let ppp = if self.agents.ppp > 0.0 {
            self.agents.ppp
        } else {
            1.0
        };
        let shown = if game {
            (self.game_px[0] > 0).then_some(self.game_px)
        } else {
            self.scene_view.rect.map(|r| {
                [
                    (r.width() * ppp).round().max(16.0) as u32,
                    (r.height() * ppp).round().max(16.0) as u32,
                ]
            })
        };
        let size = size.or(shown).unwrap_or([1280, 720]);
        let max = self.gpu.as_ref().map_or(4096, |g| g.max_size().min(4096));
        let size = [size[0].clamp(16, max), size[1].clamp(16, max)];
        let graphics = match &self.playing {
            Some(p) => p.graphics.clone(),
            None => self.graphics_settings(),
        };
        let Some(gpu) = self.gpu.as_mut() else {
            return Err("the editor draws without a GPU here: no screenshots".to_owned());
        };
        // The views' last frames drawn first: the capture's own are read back soon after
        // they're sent.
        if !gpu.finish(crate::viewport::CAPTURE_WAIT) {
            return Err("the GPU is a minute behind: try again".to_owned());
        }
        let mut assets = crate::viewport::Assets {
            db: &self.db,
            cache: &mut self.cache,
            graphics: &graphics,
        };
        let img = if game {
            gpu.capture(&self.scene, &mut assets, size)
                .ok_or("nothing to show: no camera draws the scene")?
        } else {
            self.scene_view
                .capture(&self.scene, &self.vis, &mut assets, gpu, size)
                .ok_or("the Scene view couldn't be read back")?
        };
        let png = umbara_assets::pak::encode_png(&img)?;
        Ok((
            png,
            img.width,
            img.height,
            if game { "Game" } else { "Scene" },
        ))
    }
}

/// An entity's `Parent/Child` path.
fn entity_path(scene: &Scene, e: Entity) -> String {
    let mut parts = vec![scene.name(e)];
    let mut at = scene.parent(e);
    while let Some(p) = at {
        parts.push(scene.name(p));
        at = scene.parent(p);
    }
    parts.reverse();
    parts.join("/")
}

/// A change's name made from its lines: the line, when there's one (shortened); how many.
fn edit_label(lines: &str, n: usize) -> String {
    let first = lines
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or_default();
    if n > 1 {
        return format!("{n} changes");
    }
    let words: Vec<String> = scene_edit::split_words(first)
        .unwrap_or_default()
        .into_iter()
        .take(2)
        .collect();
    words.join(" ")
}

/// The open project's assets and prefabs, for the lines.
impl EditSource for App {
    fn asset(&self, name: &str) -> Option<String> {
        if self.db.get(name).is_some() {
            return Some(name.to_owned());
        }
        let project = self.project.as_ref()?;
        let candidates = [
            PathBuf::from(name),
            project.root.join(name),
            project.assets().join(name),
        ];
        candidates
            .iter()
            .filter(|p| p.is_absolute() && p.is_file())
            .find_map(|p| {
                self.db.guid(p).map(str::to_owned).or_else(|| {
                    let canon = std::fs::canonicalize(p).ok()?;
                    self.db
                        .guid(&umbara_assets::plain_path(&canon))
                        .map(str::to_owned)
                })
            })
    }

    fn asset_path(&self, guid: &str) -> Option<PathBuf> {
        self.db.path(guid).map(Path::to_owned)
    }

    fn prefab(&mut self, guid: &str) -> Result<Rc<Prefab>, String> {
        self.load_prefab(guid)
            .ok_or_else(|| format!("{guid} can't be read as a prefab (see the console)"))
    }

    fn model(&mut self, guid: &str) -> Option<Arc<ModelData>> {
        self.cache.model(&self.db, guid).ok()
    }

    fn layer(&self, name: &str) -> Option<u8> {
        self.tags_and_layers().layer_index(name)
    }
}
