//! `check`: every asset of the project read as the editor and the game would, and what's
//! wrong with each said as `file:line: level: what`.

use std::path::{Path, PathBuf};

use umbara_assets::{AssetKind, AssetSource};

use crate::args::Args;
use crate::session::{Session, open_first};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Error,
    Warning,
}

struct Problem {
    level: Level,
    file: String,
    line: Option<usize>,
    message: String,
}

#[derive(Default)]
struct Report {
    problems: Vec<Problem>,
}

impl Report {
    fn add(&mut self, level: Level, file: &str, line: Option<usize>, message: impl Into<String>) {
        self.problems.push(Problem {
            level,
            file: file.to_owned(),
            line,
            message: message.into(),
        });
    }

    /// A parser's message, its line taken from where it says: RON's `12:5-12:9: …` or
    /// `12:5: …`, Luau's `…:12: …`.
    fn parse_error(&mut self, file: &str, message: &str) {
        let message = message.trim();
        // RON: a position first.
        if let Some((pos, rest)) = message.split_once(": ")
            && let Some(line) = pos.split(':').next().and_then(|l| l.parse::<usize>().ok())
            && pos
                .chars()
                .all(|c| c.is_ascii_digit() || c == ':' || c == '-')
        {
            return self.add(Level::Error, file, Some(line), rest.trim());
        }
        // Luau: `[string "…"]:12: message` or `syntax error: 12: message`.
        let mut found = None;
        for (i, part) in message.split(':').enumerate().skip(1) {
            if let Ok(n) = part.trim().parse::<usize>() {
                found = Some((i, n));
                break;
            }
        }
        if let Some((i, n)) = found {
            let rest: Vec<&str> = message.split(':').skip(i + 1).collect();
            return self.add(Level::Error, file, Some(n), rest.join(":").trim());
        }
        self.add(Level::Error, file, None, message);
    }
}

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(all, &["no-types", "strict"]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match open_first(&args, "check <project> [--no-types] [--strict]") {
        Ok(s) => s,
        Err(c) => return c,
    };
    let mut r = Report::default();
    for e in &s.refresh.errors {
        r.add(Level::Error, "Assets", None, e.clone());
    }
    for w in &s.refresh.warnings {
        r.add(Level::Warning, "Assets", None, w.clone());
    }
    for w in &s.project.warnings {
        r.add(Level::Warning, "umbara.toml", None, w.clone());
    }
    let assets: Vec<(String, AssetKind, PathBuf)> =
        s.db.all()
            .iter()
            .map(|a| (a.guid.clone(), a.kind, a.path.clone()))
            .collect();
    let mut scripts = Vec::new();
    for (guid, kind, path) in &assets {
        let file = s.rel(path);
        let before = r.problems.len();
        check_asset(&mut s, &mut r, guid, *kind, path, &file);
        // Types only for scripts that compile (luau-lsp would repeat the syntax errors).
        let compiled = r.problems[before..].iter().all(|p| p.level != Level::Error);
        // (A visual script's Luau is made by the engine: its nodes are checked as it compiles.)
        let graph = path.extension().is_some_and(|e| e == "uscriptgraph");
        if *kind == AssetKind::Script && compiled && !graph {
            scripts.push(path.clone());
        }
    }
    if !args.flag("no-types") && !scripts.is_empty() {
        check_types(&s, &mut r, &scripts);
    }
    r.problems
        .sort_by(|a, b| (&a.file, a.line, a.level).cmp(&(&b.file, b.line, b.level)));
    for p in &r.problems {
        let level = match p.level {
            Level::Error => "error",
            Level::Warning => "warning",
        };
        match p.line {
            Some(l) => println!("{}:{l}: {level}: {}", p.file, p.message),
            None => println!("{}: {level}: {}", p.file, p.message),
        }
    }
    let errors = r
        .problems
        .iter()
        .filter(|p| p.level == Level::Error)
        .count();
    let warnings = r.problems.len() - errors;
    eprintln!(
        "{} assets checked: {errors} error{}, {warnings} warning{}",
        assets.len(),
        if errors == 1 { "" } else { "s" },
        if warnings == 1 { "" } else { "s" }
    );
    i32::from(errors > 0 || (args.flag("strict") && warnings > 0))
}

fn check_asset(
    s: &mut Session,
    r: &mut Report,
    guid: &str,
    kind: AssetKind,
    path: &Path,
    file: &str,
) {
    let text = || std::fs::read_to_string(path);
    let parsed: Option<Result<(), String>> =
        match kind {
            AssetKind::Scene => Some(
                text()
                    .map_err(|e| e.to_string())
                    .and_then(|t| umbara_scene::Scene::from_ron("scene", &t).map(|_| ())),
            ),
            AssetKind::Prefab => Some(
                text()
                    .map_err(|e| e.to_string())
                    .and_then(|t| umbara_scene::prefab::Prefab::from_ron(guid, &t).map(|_| ())),
            ),
            // Its shader one there is: a built-in's name misspelt draws nothing right.
            AssetKind::Material => Some(
                text()
                    .map_err(|e| e.to_string())
                    .and_then(|t| umbara_assets::MaterialData::from_ron(&t))
                    .map(|m| {
                        if m.builtin_shader()
                            && umbara_assets::shader::ShaderDecl::builtin(&m.shader).is_none()
                        {
                            let line = text()
                                .ok()
                                .and_then(|t| t.lines().position(|l| l.contains(&m.shader)))
                                .map(|i| i + 1);
                            r.add(
                                Level::Error,
                                file,
                                line,
                                format!("no built-in shader \"{}\"", m.shader),
                            );
                        } else if let Some(decl) = shader_decl(s, &m.shader) {
                            // A property its shader doesn't have (misspelt, or left from
                            // another shader) does nothing.
                            let names: Vec<&str> =
                                decl.properties.iter().map(|p| p.name.as_str()).collect();
                            for key in m.properties.keys() {
                                if names.contains(&key.as_str()) {
                                    continue;
                                }
                                let line = text().ok().and_then(|t| {
                                    t.lines().position(|l| l.contains(&format!("\"{key}\"")))
                                });
                                r.add(
                                    Level::Warning,
                                    file,
                                    line.map(|i| i + 1),
                                    format!(
                                        "\"{key}\" isn't a property of its shader {}: it does nothing                                          (the shader's: {})",
                                        decl.name,
                                        names.join(", ")
                                    ),
                                );
                            }
                        }
                    }),
            ),
            AssetKind::AnimationClip => Some(
                text()
                    .map_err(|e| e.to_string())
                    .and_then(|t| umbara_scene::animation::AnimationClip::from_ron(&t).map(|_| ())),
            ),
            AssetKind::Animator => Some(text().map_err(|e| e.to_string()).and_then(|t| {
                umbara_scene::animator::AnimatorController::from_ron(&t).map(|_| ())
            })),
            AssetKind::PostProfile => Some(
                text()
                    .map_err(|e| e.to_string())
                    .and_then(|t| umbara_scene::components::PostProfile::from_ron(&t).map(|_| ())),
            ),
            AssetKind::PhysicsMaterial => {
                Some(text().map_err(|e| e.to_string()).and_then(|t| {
                    umbara_scene::components::PhysicsMaterial::from_ron(&t).map(|_| ())
                }))
            }
            AssetKind::GraphicsSettings => {
                Some(text().map_err(|e| e.to_string()).and_then(|t| {
                    umbara_scene::settings::GraphicsSettings::from_ron(&t).map(|_| ())
                }))
            }
            AssetKind::PhysicsSettings => {
                Some(text().map_err(|e| e.to_string()).and_then(|t| {
                    umbara_scene::settings::PhysicsSettings::from_ron(&t).map(|_| ())
                }))
            }
            // Every binding's controls are ones there are: a misspelt key is never pressed.
            AssetKind::InputActions => Some(
                text()
                    .map_err(|e| e.to_string())
                    .and_then(|t| umbara_script::InputActions::from_ron(&t))
                    .map(|a| {
                        let lines = text().unwrap_or_default();
                        for m in &a.maps {
                            for action in &m.actions {
                                for b in &action.bindings {
                                    for (_, path) in b.source.parts() {
                                        if umbara_script::input::control_exists(path) {
                                            continue;
                                        }
                                        let line = lines
                                            .lines()
                                            .position(|l| l.contains(&format!("\"{path}\"")))
                                            .map(|i| i + 1);
                                        r.add(
                                            Level::Error,
                                            file,
                                            line,
                                            format!(
                                                "{}/{}: there's no control \"{path}\"",
                                                m.name, action.name
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                    }),
            ),
            AssetKind::RenderTexture => Some(
                text()
                    .map_err(|e| e.to_string())
                    .and_then(|t| umbara_assets::RenderTextureData::from_ron(&t).map(|_| ())),
            ),
            AssetKind::Shader | AssetKind::ShaderGraph => {
                check_shader(r, kind, path, file);
                None
            }
            // A terrain's data: its header and its heights and splat map are whole.
            AssetKind::TerrainData => Some(
                std::fs::read(path)
                    .map_err(|e| e.to_string())
                    .and_then(|b| umbara_scene::terrain::TerrainData::from_bytes(&b).map(|_| ())),
            ),
            // A WebAssembly module: it loads, and imports only what the engine has.
            AssetKind::WasmModule => {
                match std::fs::read(path) {
                    Ok(bytes) => {
                        if let Err(e) = umbara_script::wasm::check(&bytes, file) {
                            r.add(Level::Error, file, None, e);
                        }
                    }
                    Err(e) => r.add(Level::Error, file, None, e.to_string()),
                }
                None
            }
            AssetKind::Script if path.extension().is_some_and(|e| e == "uscriptgraph") => {
                match text() {
                    Ok(t) => check_graph(r, file, &t),
                    Err(e) => r.add(Level::Error, file, None, e.to_string()),
                }
                None
            }
            AssetKind::Script => {
                match text() {
                    Ok(t) => {
                        for (line, name) in umbara_script::shadowed_globals(&t) {
                            r.add(
                                Level::Warning,
                                file,
                                Some(line),
                                format!(
                                    "the local `{name}` hides the engine's `{name}`: in this \
                                     script, `{name}` is the local"
                                ),
                            );
                        }
                        if let Err(e) = umbara_script::compile(t.as_bytes(), file) {
                            // `name:line: message`
                            let rest = e.strip_prefix(file).unwrap_or(&e);
                            let rest = rest.trim_start_matches(':');
                            r.parse_error(file, rest);
                        }
                    }
                    Err(e) => r.add(Level::Error, file, None, e.to_string()),
                }
                None
            }
            AssetKind::Model => {
                match s.cache.model(&s.db, guid) {
                    Ok(_) => {
                        for w in s.cache.take_warnings() {
                            r.add(Level::Warning, file, None, w);
                        }
                    }
                    Err(e) => r.add(Level::Error, file, None, e),
                }
                None
            }
            AssetKind::Texture => {
                if let Err(e) = s.db.load_image(guid) {
                    r.add(Level::Error, file, None, e);
                }
                None
            }
            // A synth, read as the audio engine reads it (with the recorded clips it plays).
            AssetKind::Audio if umbara_assets::is_synth(path) => {
                let (db, cache) = (&s.db, &mut s.cache);
                Some(text().map_err(|e| e.to_string()).and_then(|t| {
                    umbara_audio::read_synth(t.as_bytes(), &mut |g| cache.audio(db, g)).map(|_| ())
                }))
            }
            _ => None,
        };
    if let Some(Err(e)) = parsed {
        r.parse_error(file, &e);
    }
    if (matches!(
        kind,
        AssetKind::Scene
            | AssetKind::Prefab
            | AssetKind::Material
            | AssetKind::AnimationClip
            | AssetKind::Animator
            | AssetKind::PostProfile
            | AssetKind::GraphicsSettings
            | AssetKind::PhysicsSettings
            | AssetKind::ShaderGraph
    ) || umbara_assets::is_synth(path))
        && let Ok(t) = text()
    {
        check_references(s, r, &t, file);
    }
}

/// The shader a material names (built in, or a `.ushader` or shader graph of the project),
/// read; `None` when it can't be (said where the shader is checked).
fn shader_decl(s: &Session, shader: &str) -> Option<umbara_assets::shader::ShaderDecl> {
    if let Some(d) = umbara_assets::shader::ShaderDecl::builtin(shader) {
        return Some(d);
    }
    let info = s.db.get(shader)?;
    let text = std::fs::read_to_string(&info.path).ok()?;
    let code = if info.kind == AssetKind::ShaderGraph {
        umbara_assets::graph::ShaderGraph::from_ron(&text)
            .and_then(|g| g.to_shader())
            .ok()?
    } else {
        text
    };
    umbara_assets::shader::ShaderDecl::parse(&code).ok()
}

/// A shader (or a graph's) parsed and validated as the renderer would.
/// A visual script: it reads, each node has what it needs, and the Luau it makes compiles
/// (a mistake in it is told by the node it came from: a Code node's text).
fn check_graph(r: &mut Report, file: &str, text: &str) {
    use umbara_script::visual::ScriptGraph;
    let g = match ScriptGraph::from_ron(text) {
        Ok(g) => g,
        Err(e) => return r.parse_error(file, &e),
    };
    let name = Path::new(file)
        .file_stem()
        .map_or_else(|| "Script".to_owned(), |s| s.to_string_lossy().into_owned());
    let compiled = match g.compile(&name) {
        Ok(c) => c,
        Err(errors) => {
            for e in errors {
                let at = g.node(e.node).map(|n| n.title());
                let message = match at {
                    Some(t) => format!("node {} ({t}): {}", e.node, e.message),
                    None => e.message,
                };
                r.add(Level::Error, file, None, message);
            }
            return;
        }
    };
    if let Err(e) = umbara_script::compile(compiled.code.as_bytes(), file) {
        // `…: 12: message`: line 12 of the Luau, made by a node.
        let line = e
            .split(':')
            .filter_map(|p| p.trim().parse::<usize>().ok())
            .next();
        let node = line
            .and_then(|l| compiled.lines.get(l.wrapping_sub(1)))
            .and_then(|&id| g.node(id));
        let message = e.rsplit(": ").next().unwrap_or(&e).trim().to_owned();
        let message = match node {
            Some(n) => format!("node {} ({}): {message}", n.id, n.title()),
            None => message,
        };
        r.add(Level::Error, file, None, message);
    }
}

fn check_shader(r: &mut Report, kind: AssetKind, path: &Path, file: &str) {
    let Ok(text) = std::fs::read_to_string(path) else {
        r.add(Level::Error, file, None, "can't be read");
        return;
    };
    let code = if kind == AssetKind::ShaderGraph {
        match umbara_assets::graph::ShaderGraph::from_ron(&text).and_then(|g| g.to_shader()) {
            Ok(c) => c,
            Err(e) => {
                r.parse_error(file, &e);
                return;
            }
        }
    } else {
        text
    };
    let decl = match umbara_assets::shader::ShaderDecl::parse(&code) {
        Ok(d) => d,
        Err(e) => {
            r.add(
                Level::Error,
                file,
                (e.line > 0).then_some(e.line),
                e.message,
            );
            return;
        }
    };
    if let Err(e) = umbara_render::custom::check(&decl) {
        r.add(
            Level::Error,
            file,
            (e.line > 0).then_some(e.line),
            e.message,
        );
    }
}

/// Every GUID the text names (in quotes, with or without a `#part`) is an asset of the
/// project, and the part is one it has (a model's mesh, image, material, skin or clip; a
/// sprite sheet's frame).
fn check_references(s: &mut Session, r: &mut Report, text: &str, file: &str) {
    let mut at = 0;
    while let Some(start) = text[at..].find('"') {
        let open = at + start + 1;
        let Some(len) = text[open..].find('"') else {
            break;
        };
        let lit = &text[open..open + len];
        at = open + len + 1;
        let (guid, part) = lit.split_once('#').unwrap_or((lit, ""));
        if guid.len() != 32 || !guid.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let line = text[..open].matches('\n').count() + 1;
        let Some(info) = s.db.get(guid) else {
            r.add(
                Level::Error,
                file,
                Some(line),
                format!("refers to {lit}, which isn't an asset of the project"),
            );
            continue;
        };
        if part.is_empty() {
            continue;
        }
        let (kind, path) = (info.kind, s.rel(&info.path));
        let frames = info.texture.frames();
        // `m3@1`: a model's mesh at a level of detail (made simplified when it's drawn).
        let (part, level) = match part.split_once('@') {
            Some((p, l)) => (p, Some(l)),
            None => (part, None),
        };
        let (letter, n) = split_part(part);
        let level_ok = level.is_none_or(|l| letter == "m" && l.parse::<u32>().is_ok());
        let ok = level_ok
            && match (kind, letter) {
                (AssetKind::Texture, "f") => n.is_some_and(|n| n < frames),
                (AssetKind::Model, _) => match s.cache.model(&s.db, guid) {
                    Ok(m) => match letter {
                        "m" | "mat" => n.is_some_and(|n| (n as usize) < m.meshes.len()),
                        "t" => n.is_some_and(|n| (n as usize) < m.images.len()),
                        "s" => n.is_some_and(|n| (n as usize) < m.skins.len()),
                        "a" => n.is_some_and(|n| (n as usize) < m.animations.len()),
                        _ => false,
                    },
                    Err(_) => true, // Said where the model is checked.
                },
                _ => false,
            };
        if !level_ok {
            r.add(
                Level::Error,
                file,
                Some(line),
                format!(
                    "refers to {lit}: a level of detail (@1, @2…) follows a model's mesh (#m0@1)"
                ),
            );
        } else if !ok {
            r.add(
                Level::Error,
                file,
                Some(line),
                format!("refers to {lit}: {path} has no {part}"),
            );
        }
    }
}

/// `mat3` → ("mat", 3); `m12` → ("m", 12).
fn split_part(part: &str) -> (&str, Option<u32>) {
    let i = part
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(part.len());
    (&part[..i], part[i..].parse().ok())
}

/// The scripts' types checked by luau-lsp against the engine's API, when it's found: on the
/// `PATH`, in `UMBARA_LUAU_LSP`, or in a `tools/luau-lsp` folder above this program.
fn check_types(s: &Session, r: &mut Report, scripts: &[PathBuf]) {
    let Some(lsp) = luau_lsp() else {
        r.add(
            Level::Warning,
            "Assets",
            None,
            "luau-lsp wasn't found: scripts' types weren't checked (set UMBARA_LUAU_LSP)",
        );
        return;
    };
    let types = s.root().join(umbara_editor::project::LIBRARY).join("Types");
    let defs = types.join("umbara.d.luau");
    if std::fs::create_dir_all(&types)
        .and_then(|()| std::fs::write(&defs, umbara_script::DEFINITIONS))
        .is_err()
    {
        return;
    }
    // From the project's folder, with paths relative to it: what it prints names them so.
    let out = std::process::Command::new(&lsp)
        .current_dir(s.root())
        .arg("analyze")
        .arg("--definitions=Library/Types/umbara.d.luau")
        .arg("--platform=standard")
        .args(scripts.iter().map(|p| s.rel(p)))
        .output();
    let Ok(out) = out else {
        r.add(Level::Warning, "Assets", None, "luau-lsp couldn't run");
        return;
    };
    // `path(line,col): Kind: message`
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    for l in text.lines() {
        let Some((head, message)) = l.split_once("): ") else {
            continue;
        };
        let Some((path, pos)) = head.rsplit_once('(') else {
            continue;
        };
        let line = pos.split(',').next().and_then(|n| n.parse().ok());
        // Type and syntax errors fail; lints (an unused variable) are warnings.
        let (kind, what) = message.split_once(": ").unwrap_or(("", message));
        let level = if kind.ends_with("Error") {
            Level::Error
        } else {
            Level::Warning
        };
        r.add(
            level,
            path.trim_start_matches("./"),
            line,
            format!("{what} ({kind})"),
        );
    }
}

fn luau_lsp() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("UMBARA_LUAU_LSP") {
        return Some(PathBuf::from(p));
    }
    let exe = if cfg!(windows) {
        "luau-lsp.exe"
    } else {
        "luau-lsp"
    };
    if let Some(path) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&path) {
            if d.join(exe).is_file() {
                return Some(d.join(exe));
            }
        }
    }
    let me = std::env::current_exe().ok()?;
    me.ancestors()
        .map(|d| d.join("tools").join("luau-lsp").join(exe))
        .find(|p| p.is_file())
}
