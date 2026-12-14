//! Edit > Preferences: what each user sets for themselves, whatever the project (kept with the
//! editor's own state, not in the project): the theme, the external script editor, the scene
//! camera, and the keyboard shortcuts.

use std::collections::BTreeMap;
use std::path::Path;

use egui::{RichText, Ui, vec2};
use serde::{Deserialize, Serialize};

use crate::shortcuts::{Command, Keymap, Keys};
use crate::theme::{self, ThemeKind, Tokens};
use crate::widgets;

/// What opens scripts (double-click in Project, a Console error, the script's Edit button).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptEditor {
    /// VS Code if it's installed, else the system's.
    #[default]
    Auto,
    VsCode,
    /// Whatever the system opens `.luau` files with.
    System,
    /// A program of the user's, with arguments.
    Custom,
}

impl ScriptEditor {
    pub const ALL: [ScriptEditor; 4] = [
        ScriptEditor::Auto,
        ScriptEditor::VsCode,
        ScriptEditor::System,
        ScriptEditor::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ScriptEditor::Auto => "Automatic (VS Code if installed)",
            ScriptEditor::VsCode => "Visual Studio Code",
            ScriptEditor::System => "System default",
            ScriptEditor::Custom => "Custom…",
        }
    }
}

/// How the Scene view smooths edges (a preference: it's the editor's view, not the game's).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SceneAntiAliasing {
    None,
    #[default]
    Smaa,
}

impl SceneAntiAliasing {
    pub const ALL: [SceneAntiAliasing; 2] = [SceneAntiAliasing::None, SceneAntiAliasing::Smaa];

    pub fn label(self) -> &'static str {
        match self {
            SceneAntiAliasing::None => "None",
            SceneAntiAliasing::Smaa => "SMAA",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub script_editor: ScriptEditor,
    /// The custom editor's program.
    pub editor_path: String,
    /// Its arguments: `$(File)` and `$(Line)` are replaced.
    pub editor_args: String,
    /// How fast the scene camera turns with the mouse (1 = normal).
    pub look_sensitivity: f32,
    /// How fast the wheel zooms the scene camera (1 = normal).
    pub zoom_speed: f32,
    /// Shortcuts the user changed, by command id ("" = none).
    pub shortcuts: BTreeMap<String, String>,
    /// The most frames a second the editor draws (0: no limit), except in Play mode with
    /// the game's VSync off, when the Game view runs as fast as it can.
    pub frame_rate_limit: u32,
    /// Blender's program, for `.blend` models; empty: look for it.
    pub blender_path: String,
    /// The interface's font.
    pub font: crate::theme::UiFont,
    /// The Scene view's anti-aliasing.
    pub scene_anti_aliasing: SceneAntiAliasing,
    /// How big the interface is drawn (1 = as designed); Ctrl + and Ctrl - change it too.
    pub ui_scale: f32,
    /// Ask GitHub every 12 hours whether a newer Umbara is out (a pill on the play bar).
    pub check_updates: bool,
    /// Play runs the scripts where Visual Studio Code can debug them (on this port of this
    /// computer): breakpoints, stepping, variables. They run interpreted then.
    pub debug_scripts: bool,
    pub debugger_port: u16,
    /// AI agents (Claude Code, other MCP clients) may connect to the editor: an MCP server on
    /// this port of this computer (see [`crate::agent_server`]).
    pub agent_server: bool,
    pub agent_port: u16,
}

/// Where the editor listens for Visual Studio Code's debugger, unless told otherwise.
pub const DEBUGGER_PORT: u16 = 21110;

/// The interface scales offered, as fractions of the designed size.
pub const UI_SCALES: [f32; 9] = [0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5];

/// A scale as a percentage ("125%").
pub fn scale_label(s: f32) -> String {
    format!("{}%", (s * 100.0).round())
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            script_editor: ScriptEditor::Auto,
            editor_path: String::new(),
            editor_args: "\"$(File)\"".to_owned(),
            look_sensitivity: 1.0,
            zoom_speed: 1.0,
            shortcuts: BTreeMap::new(),
            frame_rate_limit: 240,
            blender_path: String::new(),
            font: crate::theme::UiFont::default(),
            scene_anti_aliasing: SceneAntiAliasing::Smaa,
            ui_scale: 1.0,
            check_updates: true,
            debug_scripts: true,
            debugger_port: DEBUGGER_PORT,
            agent_server: false,
            agent_port: crate::agent_server::DEFAULT_PORT,
        }
    }
}

impl Preferences {
    /// The interface's scale, kept within what's usable (a broken file can't shrink it away).
    pub fn interface_scale(&self) -> f32 {
        if self.ui_scale.is_finite() {
            self.ui_scale.clamp(0.5, 3.0)
        } else {
            1.0
        }
    }

    pub fn keymap(&self) -> Keymap {
        Keymap::new(self.shortcuts.clone())
    }

    /// Opens `file` (at `line`, when the editor can) in the chosen script editor.
    pub fn open_script(&self, file: &Path, line: Option<u32>) -> Result<(), String> {
        let line = line.unwrap_or(1);
        let editor = match self.script_editor {
            ScriptEditor::Auto if vscode_installed() => ScriptEditor::VsCode,
            ScriptEditor::Auto => ScriptEditor::System,
            e => e,
        };
        match editor {
            ScriptEditor::VsCode => {
                let target = format!("{}:{line}", file.display());
                run(code_command(&["-g", &target])).map_err(|e| format!("VS Code: {e}"))
            }
            ScriptEditor::Custom if !self.editor_path.trim().is_empty() => {
                let args = expand_args(&self.editor_args, file, line);
                let mut cmd = std::process::Command::new(self.editor_path.trim());
                cmd.args(args);
                run(cmd).map_err(|e| format!("{}: {e}", self.editor_path.trim()))
            }
            _ => open::that_detached(file).map_err(|e| format!("{}: {e}", file.display())),
        }
    }
}

/// The custom editor's arguments, `$(File)` and `$(Line)` filled in. Quotes group words.
pub fn expand_args(args: &str, file: &Path, line: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in args.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    let file = file.display().to_string();
    out.into_iter()
        .map(|a| {
            a.replace("$(File)", &file)
                .replace("$(Line)", &line.to_string())
        })
        .collect()
}

/// `code`, through `cmd` on Windows (it's a batch file there), without a console window.
fn code_command(args: &[&str]) -> std::process::Command {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg("code");
        c
    } else {
        std::process::Command::new("code")
    };
    cmd.args(args);
    cmd
}

/// Starts `cmd` without waiting for it, and without a console window on Windows.
fn run(mut cmd: std::process::Command) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn().map(|_| ())
}

/// Whether `code` is on the PATH.
pub fn vscode_installed() -> bool {
    let names: &[&str] = if cfg!(windows) {
        &["code.cmd", "code.exe"]
    } else {
        &["code"]
    };
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| names.iter().any(|n| dir.join(n).is_file()))
    })
}

/// The sections of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    General,
    ExternalTools,
    SceneView,
    Shortcuts,
}

/// The Preferences window's own state.
#[derive(Default)]
pub struct PreferencesWindow {
    pub open: bool,
    page: Page,
    /// The command waiting for keys.
    listening: Option<Command>,
    filter: String,
    /// General > Reset Layout was pressed: the editor puts its panels back.
    pub reset_layout: bool,
    /// The agent server as it is (set by the editor before the window shows).
    pub agents: AgentsShown,
    /// External Tools > AI Agents > New Token was pressed: the editor makes another.
    pub new_agent_token: bool,
}

/// The agent server as Preferences shows it.
#[derive(Clone, Debug, Default)]
pub struct AgentsShown {
    /// Where it listens, and the command that connects Claude Code (while it runs).
    pub url: Option<String>,
    pub command: Option<String>,
    /// The session's token.
    pub token: String,
    /// Why it couldn't start.
    pub error: Option<String>,
}

impl PreferencesWindow {
    /// Whether a shortcut is being recorded: the keys pressed are for it, not for the
    /// commands they're bound to.
    pub fn recording(&self) -> bool {
        self.open && self.listening.is_some()
    }

    /// Waits for the keys of `c` (as clicking its shortcut does).
    pub fn record(&mut self, c: Command) {
        self.listening = Some(c);
    }

    /// Shows the window. Returns whether anything changed (to save it).
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        prefs: &mut Preferences,
        theme_kind: &mut ThemeKind,
    ) -> bool {
        if !self.open {
            return false;
        }
        let t = Tokens::get(ctx);
        let mut changed = false;
        // Keys for the command waiting for them. Ctrl+C, Ctrl+X and Ctrl+V come as Copy, Cut
        // and Paste rather than key presses.
        if let Some(c) = self.listening {
            let got = ctx.input_mut(|i| {
                let mut got = crate::shortcuts::clipboard_keys(i)
                    .last()
                    .map(|&k| (k, i.modifiers));
                for e in &i.events {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } = e
                    {
                        got = Some((*key, *modifiers));
                    }
                }
                if got.is_some() {
                    i.events.clear();
                }
                got
            });
            if let Some((key, m)) = got {
                self.listening = None;
                if key != egui::Key::Escape {
                    let mut map = prefs.keymap();
                    map.set(
                        c,
                        Some(Keys {
                            ctrl: m.command,
                            shift: m.shift,
                            alt: m.alt,
                            key,
                        }),
                    );
                    prefs.shortcuts = map.changed().clone();
                    changed = true;
                }
            }
        }
        let mut open = true;
        egui::Window::new("Preferences")
            // In the middle of the editor, not over its panels' corner.
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .default_size(vec2(760.0, 520.0))
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(150.0);
                        for (p, label) in [
                            (Page::General, "General"),
                            (Page::ExternalTools, "External Tools"),
                            (Page::SceneView, "Scene View"),
                            (Page::Shortcuts, "Shortcuts"),
                        ] {
                            if ui
                                .add_sized(
                                    vec2(150.0, 26.0),
                                    egui::Button::selectable(self.page == p, label),
                                )
                                .clicked()
                            {
                                self.page = p;
                            }
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_min_width(540.0);
                        changed |= match self.page {
                            Page::General => {
                                general_ui(ui, theme_kind, prefs, &t, &mut self.reset_layout)
                            }
                            Page::ExternalTools => {
                                tools_ui(ui, prefs, &t, &self.agents, &mut self.new_agent_token)
                            }
                            Page::SceneView => scene_ui(ui, prefs, &t),
                            Page::Shortcuts => self.shortcuts_ui(ui, prefs, &t),
                        };
                    });
                });
            });
        crate::widgets::close_hover(ctx, crate::widgets::window_id("Preferences"));
        self.open = open;
        if !open {
            self.listening = None;
        }
        changed
    }

    fn shortcuts_ui(&mut self, ui: &mut Ui, prefs: &mut Preferences, t: &Tokens) -> bool {
        let mut changed = false;
        let mut map = prefs.keymap();
        ui.horizontal(|ui| {
            widgets::search_field(ui, &mut self.filter, "Search", 240.0);
            if ui.button("Reset All").clicked() {
                map.reset_all();
                changed = true;
            }
        });
        ui.label(
            RichText::new("Click a shortcut, then press the new keys (Esc keeps the old ones).")
                .size(11.5)
                .color(t.text_faint),
        );
        ui.add_space(6.0);
        let filter = self.filter.to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("shortcuts")
            .max_height(420.0)
            .show(ui, |ui| {
                let mut group = "";
                egui::Grid::new("shortcut-grid")
                    .num_columns(3)
                    .spacing(vec2(14.0, 4.0))
                    .show(ui, |ui| {
                        for &c in Command::ALL {
                            let label = c.label();
                            if !filter.is_empty()
                                && !label.to_lowercase().contains(&filter)
                                && !c.group().to_lowercase().contains(&filter)
                            {
                                continue;
                            }
                            if c.group() != group {
                                group = c.group();
                                ui.label(RichText::new(group).font(theme::semibold(13.0)));
                                ui.end_row();
                            }
                            ui.label(label);
                            let listening = self.listening == Some(c);
                            let text = if listening {
                                "Press keys…".to_owned()
                            } else {
                                let k = map.text(c);
                                if k.is_empty() { "—".to_owned() } else { k }
                            };
                            let conflicts = map.conflicts(c);
                            let mut b = egui::Button::selectable(listening, text);
                            if !conflicts.is_empty() {
                                b = b.stroke(egui::Stroke::new(1.0, t.warning));
                            }
                            let mut r = ui.add_sized(vec2(170.0, 22.0), b);
                            if !conflicts.is_empty() {
                                let names: Vec<&str> =
                                    conflicts.iter().map(|c| c.label()).collect();
                                r = r.on_hover_text(format!("Also used by {}", names.join(", ")));
                            }
                            if r.clicked() {
                                self.record(c);
                            }
                            ui.horizontal(|ui| {
                                if ui
                                    .small_button("None")
                                    .on_hover_text("No shortcut")
                                    .clicked()
                                {
                                    map.set(c, None);
                                    changed = true;
                                }
                                if map.changed().contains_key(c.id())
                                    && ui.small_button("Reset").clicked()
                                {
                                    map.reset(c);
                                    changed = true;
                                }
                            });
                            ui.end_row();
                        }
                    });
            });
        if changed {
            prefs.shortcuts = map.changed().clone();
        }
        changed
    }
}

fn heading(ui: &mut Ui, text: &str, t: &Tokens, help: &str) {
    ui.label(RichText::new(text).font(theme::semibold(14.0)));
    if !help.is_empty() {
        ui.label(RichText::new(help).size(11.5).color(t.text_faint));
    }
    ui.add_space(6.0);
}

fn general_ui(
    ui: &mut Ui,
    theme_kind: &mut ThemeKind,
    prefs: &mut Preferences,
    t: &Tokens,
    reset_layout: &mut bool,
) -> bool {
    heading(ui, "Appearance", t, "");
    let mut changed = false;
    egui::Grid::new("pref-appearance")
        .num_columns(2)
        .spacing(vec2(16.0, 8.0))
        .show(ui, |ui| {
            ui.label("Theme");
            widgets::combo("pref-theme")
                .selected_text(theme_kind.label())
                .width(200.0)
                .show_ui(ui, |ui| {
                    for k in ThemeKind::ALL {
                        changed |= ui.selectable_value(theme_kind, k, k.label()).changed();
                    }
                });
            ui.end_row();
            ui.label("Font");
            widgets::combo("pref-font")
                .selected_text(prefs.font.label())
                .width(200.0)
                .height(300.0)
                .show_ui(ui, |ui| {
                    for f in crate::theme::UiFont::ALL {
                        changed |= ui.selectable_value(&mut prefs.font, f, f.label()).changed();
                    }
                });
            ui.end_row();
            ui.label("Interface Scale").on_hover_text(
                "How big panels, text and icons are drawn. Ctrl + and Ctrl - change it too, \
                 Ctrl 0 puts it back to 100%.",
            );
            let current = prefs.interface_scale();
            widgets::combo("pref-ui-scale")
                .selected_text(scale_label(current))
                .width(200.0)
                .show_ui(ui, |ui| {
                    for s in UI_SCALES {
                        if ui
                            .selectable_label((current - s).abs() < 0.005, scale_label(s))
                            .clicked()
                        {
                            prefs.ui_scale = s;
                            changed = true;
                        }
                    }
                });
            ui.end_row();
        });
    ui.add_space(12.0);
    heading(ui, "Updates", t, "");
    changed |= ui
        .checkbox(
            &mut prefs.check_updates,
            "Check GitHub for a new version every 12 hours",
        )
        .on_hover_text("A newer release shows as a pill at the right of the play bar")
        .changed();
    ui.add_space(12.0);
    heading(ui, "Script Debugging", t, "");
    changed |= ui
        .checkbox(
            &mut prefs.debug_scripts,
            "Let Visual Studio Code debug scripts in Play mode",
        )
        .on_hover_text(
            "Breakpoints, stepping and variables, from the Umbara extension's \"Attach\".              Scripts run interpreted while this is on (a little slower). Takes effect on the              next Play.",
        )
        .changed();
    ui.horizontal(|ui| {
        ui.add_enabled_ui(prefs.debug_scripts, |ui| {
            ui.label("Port");
            changed |= ui
                .add(egui::DragValue::new(&mut prefs.debugger_port).range(1024..=65535))
                .on_hover_text("Where the editor listens: the port in .vscode/launch.json")
                .changed();
        });
    });
    ui.add_space(12.0);
    heading(ui, "Layout", t, "");
    if ui
        .button("Reset Layout")
        .on_hover_text(
            "The panels back to their first sizes, the Scene, Project and Inspector tabs shown, \
             nothing maximized and the floating windows back in place",
        )
        .clicked()
    {
        *reset_layout = true;
    }
    changed
}

fn tools_ui(
    ui: &mut Ui,
    prefs: &mut Preferences,
    t: &Tokens,
    agents: &AgentsShown,
    new_token: &mut bool,
) -> bool {
    heading(
        ui,
        "External Script Editor",
        t,
        "What opens scripts: a double-click in Project, an error in the Console (at its line), \
         a script's Edit button.",
    );
    let mut changed = false;
    egui::Grid::new("tools")
        .num_columns(2)
        .spacing(vec2(12.0, 6.0))
        .show(ui, |ui| {
            ui.label("Editor");
            widgets::combo("pref-editor")
                .selected_text(prefs.script_editor.label())
                .width(280.0)
                .show_ui(ui, |ui| {
                    for e in ScriptEditor::ALL {
                        changed |= ui
                            .selectable_value(&mut prefs.script_editor, e, e.label())
                            .changed();
                    }
                });
            ui.end_row();
            if prefs.script_editor == ScriptEditor::Custom {
                ui.label("Program");
                ui.horizontal(|ui| {
                    changed |= ui
                        .add(widgets::text_field(&mut prefs.editor_path).desired_width(300.0))
                        .changed();
                    if ui.button("Browse…").clicked()
                        && let Some(p) = rfd::FileDialog::new().pick_file()
                    {
                        prefs.editor_path = p.display().to_string();
                        changed = true;
                    }
                });
                ui.end_row();
                ui.label("Arguments");
                changed |= ui
                    .add(widgets::text_field(&mut prefs.editor_args).desired_width(300.0))
                    .changed();
                ui.end_row();
                ui.label("");
                ui.label(
                    RichText::new("$(File) is the script, $(Line) the line.")
                        .size(11.5)
                        .color(t.text_faint),
                );
                ui.end_row();
            }
        });
    if prefs.script_editor == ScriptEditor::Auto {
        let found = if vscode_installed() {
            "VS Code was found."
        } else {
            "VS Code wasn't found: scripts open with the system's editor."
        };
        ui.label(RichText::new(found).size(11.5).color(t.text_faint));
    }
    ui.add_space(14.0);
    heading(
        ui,
        "Blender",
        t,
        "Models saved as .blend are imported through Blender: it exports them in the \
         background (modifiers applied, with their lights and cameras).",
    );
    egui::Grid::new("tools-blender")
        .num_columns(2)
        .spacing(vec2(12.0, 6.0))
        .show(ui, |ui| {
            ui.label("Program");
            ui.horizontal(|ui| {
                changed |= ui
                    .add(
                        widgets::text_field(&mut prefs.blender_path)
                            .hint_text("Found by itself")
                            .desired_width(300.0),
                    )
                    .changed();
                if ui.button("Browse…").clicked()
                    && let Some(p) = rfd::FileDialog::new().pick_file()
                {
                    prefs.blender_path = p.display().to_string();
                    changed = true;
                }
            });
            ui.end_row();
        });
    umbara_assets::blender::set_path(Some(prefs.blender_path.trim().into()));
    let found = match umbara_assets::blender::find() {
        Some(p) => format!("Blender: {}", p.display()),
        None => "Blender wasn't found: .blend models can't be imported.".to_owned(),
    };
    ui.label(RichText::new(found).size(11.5).color(t.text_faint));
    ui.add_space(14.0);
    changed |= agents_ui(ui, prefs, t, agents, new_token);
    changed
}

/// External Tools > AI Agents: the MCP server, off unless turned on; its address and token,
/// and the command that connects Claude Code, to copy.
fn agents_ui(
    ui: &mut Ui,
    prefs: &mut Preferences,
    t: &Tokens,
    agents: &AgentsShown,
    new_token: &mut bool,
) -> bool {
    heading(
        ui,
        "AI Agents",
        t,
        "An MCP server for Claude Code and other agents: they see what you select, play and          pause the game, run Luau in it, read the console and the profiler, take screenshots          and change the open scene (each change undoable with Ctrl+Z). Only on this computer,          and only with the token below.",
    );
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui
            .checkbox(
                &mut prefs.agent_server,
                "Let AI agents connect to the editor",
            )
            .changed();
        ui.add_space(12.0);
        ui.label("Port");
        changed |= ui
            .add(egui::DragValue::new(&mut prefs.agent_port).range(1024..=65535))
            .on_hover_text("Where the editor listens, on 127.0.0.1")
            .changed();
    });
    if !prefs.agent_server {
        return changed;
    }
    if let Some(e) = &agents.error {
        ui.label(
            RichText::new(format!("The server couldn't start: {e}"))
                .size(11.5)
                .color(t.danger),
        );
        return changed;
    }
    let (Some(url), Some(command)) = (&agents.url, &agents.command) else {
        return changed;
    };
    egui::Grid::new("agents")
        .num_columns(2)
        .spacing(vec2(12.0, 6.0))
        .show(ui, |ui| {
            ui.label("Address");
            ui.label(RichText::new(url).monospace());
            ui.end_row();
            ui.label("Token");
            ui.horizontal(|ui| {
                // Shown in part: enough to tell it from another.
                let tail = agents.token.get(agents.token.len().saturating_sub(4)..);
                ui.label(RichText::new(format!("••••••••{}", tail.unwrap_or(""))).monospace());
                if ui
                    .button("Copy Token")
                    .on_hover_text("New each time the editor starts")
                    .clicked()
                {
                    ui.ctx().copy_text(agents.token.clone());
                }
                if ui
                    .button("New Token")
                    .on_hover_text("Agents connected with the old one are let go")
                    .clicked()
                {
                    *new_token = true;
                }
            });
            ui.end_row();
        });
    ui.add_space(4.0);
    if ui
        .button("Copy the Claude Code Command")
        .on_hover_text(command.as_str())
        .clicked()
    {
        ui.ctx().copy_text(command.clone());
    }
    ui.label(
        RichText::new(
            "Run it in a terminal (in the project's folder) to connect Claude Code; run it              again with the new token after the editor restarts.",
        )
        .size(11.5)
        .color(t.text_faint),
    );
    changed
}

fn scene_ui(ui: &mut Ui, prefs: &mut Preferences, t: &Tokens) -> bool {
    heading(
        ui,
        "Scene Camera",
        t,
        "The flying speed changes with the wheel while flying (right mouse button held).",
    );
    let mut changed = false;
    egui::Grid::new("scene-prefs")
        .num_columns(2)
        .spacing(vec2(12.0, 6.0))
        .show(ui, |ui| {
            ui.label("Look sensitivity");
            changed |= ui
                .add(|ui: &mut Ui| {
                    crate::widgets::slider_with(
                        ui,
                        &mut prefs.look_sensitivity,
                        0.1..=4.0,
                        crate::widgets::SliderOpts {
                            width: Some(220.0),
                            ..Default::default()
                        },
                    )
                })
                .changed();
            ui.end_row();
            ui.label("Zoom speed");
            changed |= ui
                .add(|ui: &mut Ui| {
                    crate::widgets::slider_with(
                        ui,
                        &mut prefs.zoom_speed,
                        0.1..=4.0,
                        crate::widgets::SliderOpts {
                            width: Some(220.0),
                            ..Default::default()
                        },
                    )
                })
                .changed();
            ui.end_row();
            ui.label("Anti-aliasing").on_hover_text(
                "How the Scene view smooths edges. The game's cameras have their own.",
            );
            crate::widgets::combo("scene-anti-aliasing")
                .selected_text(prefs.scene_anti_aliasing.label())
                .width(220.0)
                .show_ui(ui, |ui| {
                    for a in SceneAntiAliasing::ALL {
                        changed |= ui
                            .selectable_value(&mut prefs.scene_anti_aliasing, a, a.label())
                            .changed();
                    }
                });
            ui.end_row();
            ui.label("Frame rate limit").on_hover_text(
                "The most frames a second the editor draws. In Play mode with the game's \
                 VSync off, the Game view runs as fast as it can.",
            );
            let label = |n: u32| {
                if n == 0 {
                    "No limit".to_owned()
                } else {
                    format!("{n} FPS")
                }
            };
            crate::widgets::combo("frame-rate-limit")
                .selected_text(label(prefs.frame_rate_limit))
                .show_ui(ui, |ui| {
                    for n in [60, 120, 144, 165, 240, 360, 0] {
                        if ui
                            .selectable_label(prefs.frame_rate_limit == n, label(n))
                            .clicked()
                        {
                            prefs.frame_rate_limit = n;
                            changed = true;
                        }
                    }
                });
            ui.end_row();
        });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_editor_arguments_take_the_file_and_line() {
        let file = Path::new("C:/My Game/Assets/Player.luau");
        assert_eq!(
            expand_args("\"$(File)\" --line $(Line)", file, 12),
            vec!["C:/My Game/Assets/Player.luau", "--line", "12"]
        );
        assert_eq!(
            expand_args("-g $(File):$(Line)", file, 3),
            vec!["-g", "C:/My Game/Assets/Player.luau:3"]
        );
        assert!(expand_args("", file, 1).is_empty());
        assert_eq!(expand_args("\"\"", file, 1), vec![""]);
    }

    #[test]
    fn preferences_keep_what_the_user_set() {
        assert_eq!(Preferences::default().frame_rate_limit, 240);
        assert_eq!(
            Preferences::default().scene_anti_aliasing,
            SceneAntiAliasing::Smaa,
            "the Scene view smooths its edges unless told not to"
        );
        let mut p = Preferences {
            script_editor: ScriptEditor::Custom,
            zoom_speed: 2.0,
            frame_rate_limit: 0,
            ..Default::default()
        };
        let mut map = p.keymap();
        map.set(Command::Save, None);
        p.shortcuts = map.changed().clone();
        let text = ron::to_string(&p).unwrap_or_default();
        let back: Preferences = ron::from_str(&text).unwrap_or_default();
        assert_eq!(back, p);
        assert_eq!(back.keymap().get(Command::Save), None);
        // Old files without these fields read as the defaults.
        let old: Preferences = ron::from_str("()").unwrap_or_default();
        assert_eq!(old, Preferences::default());
    }

    /// The interface's scale: 100% unless chosen, saved, and never out of a usable range.
    #[test]
    fn the_interface_scale_is_kept_usable() {
        assert_eq!(Preferences::default().interface_scale(), 1.0);
        let p = Preferences {
            ui_scale: 1.25,
            ..Default::default()
        };
        let back: Preferences =
            ron::from_str(&ron::to_string(&p).unwrap_or_default()).unwrap_or_default();
        assert_eq!(back.interface_scale(), 1.25);
        let tiny = Preferences {
            ui_scale: 0.01,
            ..Default::default()
        };
        assert_eq!(tiny.interface_scale(), 0.5);
        let broken = Preferences {
            ui_scale: f32::NAN,
            ..Default::default()
        };
        assert_eq!(broken.interface_scale(), 1.0);
        assert_eq!(scale_label(1.25), "125%");
        assert!(UI_SCALES.contains(&1.0));
    }
}
