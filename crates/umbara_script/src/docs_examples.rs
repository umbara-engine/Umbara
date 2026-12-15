//! The Luau in the docs (`docs/**/*.md`, its ```lua blocks) held to the engine: the
//! signatures they show name the API as declared, every example compiles, the whole scripts
//! type-check in strict mode (and the snippets in non-strict) with luau-lsp, and the whole
//! scripts that need nothing set up run without an error.

use std::path::{Path, PathBuf};

use crate::Input;
use crate::api_tests::Probe;

/// A ```lua block: its file (from `docs/`), the line its code starts on, and the code.
pub(crate) struct Block {
    pub file: String,
    pub line: usize,
    pub code: String,
}

impl Block {
    pub(crate) fn at(&self) -> String {
        format!("docs/{}:{}", self.file, self.line)
    }

    /// The lines that aren't blank or comments.
    fn lines(&self) -> impl Iterator<Item = &str> {
        self.code
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("--"))
    }

    /// A list of signatures (`Physics.raycast(origin: vector, …): RaycastHit?`,
    /// `Physics.gravity: vector`, `entity:clone(position?)`), not code to run.
    fn is_signatures(&self) -> bool {
        self.lines().next().is_some() && self.lines().all(is_signature)
    }

    /// A script as a file holds one: it returns its class.
    pub(crate) fn is_whole(&self) -> bool {
        self.code.lines().any(|l| {
            l.strip_prefix("return ").is_some_and(|n| {
                !n.is_empty() && n.trim().chars().all(|c| c.is_alphanumeric() || c == '_')
            })
        })
    }
}

fn docs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs")
}

fn markdown(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        // `docs/plans`: working notes kept out of the repository (quoting scripts as they
        // were, with gaps), not the docs.
        if p.is_dir() && p.file_name().is_some_and(|n| n == "plans") && dir == docs() {
            continue;
        }
        if p.is_dir() {
            markdown(&p, out);
        } else if p.extension().is_some_and(|x| x == "md") {
            out.push(p);
        }
    }
}

pub(crate) fn blocks() -> Vec<Block> {
    let root = docs();
    let mut files = Vec::new();
    markdown(&root, &mut files);
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        let name = f.strip_prefix(&root).map_or_else(
            |_| f.display().to_string(),
            |p| p.to_string_lossy().replace('\\', "/"),
        );
        let mut lines = text.lines().enumerate();
        while let Some((i, l)) = lines.next() {
            if l.trim_end() != "```lua" {
                continue;
            }
            let mut code = String::new();
            for (_, l) in lines.by_ref() {
                if l.trim_end() == "```" {
                    break;
                }
                code.push_str(l);
                code.push('\n');
            }
            out.push(Block {
                file: name.clone(),
                line: i + 2,
                code,
            });
        }
    }
    out
}

/// `Name.key(…)`, `Name.key: type` or `value:method(…)`, with types or a return type
/// (code calling something has neither).
fn is_signature(l: &str) -> bool {
    let name_end = l
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == ':'))
        .unwrap_or(l.len());
    let (mut name, mut rest) = l.split_at(name_end);
    // `Physics.gravity: vector`: the colon is the type's.
    if let Some(n) = name.strip_suffix(':') {
        (name, rest) = (n, &l[name_end - 1..]);
    }
    if name.is_empty() || !name.chars().next().is_some_and(char::is_alphabetic) {
        return false;
    }
    if let Some(ty) = rest.strip_prefix(": ") {
        // A property: `Physics.gravity: vector`.
        return name.contains('.') && !ty.is_empty();
    }
    let Some(args) = rest.strip_prefix('(') else {
        return false;
    };
    let Some(close) = args.rfind(')') else {
        return false;
    };
    let (inside, after) = (&args[..close], &args[close + 1..]);
    after.starts_with(": ")
        || inside.contains(": ")
        || inside.contains('?')
        || (after.is_empty()
            && name.contains(':')
            && inside.split(',').all(|a| {
                let a = a.trim();
                a.is_empty()
                    || a.chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || c == '?' || c == '.')
            }))
}

/// What a signature line names, as `contract::api_names` lists it: `Physics.raycast`, or
/// `:clone` for a method.
fn signature_name(l: &str) -> String {
    let name: String = l
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.' || *c == ':')
        .collect();
    let name = name.trim_end_matches(':');
    match name.rsplit_once(':') {
        Some((_, method)) => format!(":{method}"),
        None => name.to_owned(),
    }
}

/// Names a signature may show that aren't the API's own: the class a script makes and the
/// functions it defines for the engine to call are declared on `GameScript`.
fn script_side(name: &str) -> bool {
    name.starts_with("GameScript") || name.starts_with("Range") || name == "Entity"
}

#[test]
fn documented_signatures_name_the_api() {
    let names = crate::contract::api_names(crate::DEFINITIONS);
    let blocks = blocks();
    assert!(blocks.len() > 100, "the docs' examples: {}", blocks.len());
    let mut wrong = Vec::new();
    let mut seen = 0;
    for b in blocks.iter().filter(|b| b.is_signatures()) {
        for l in b.lines() {
            seen += 1;
            let name = signature_name(l);
            // A global function (`wait(…)`), a global table (`Physics.x`) or a method.
            let known = names.contains(&name)
                || script_side(&name)
                || crate::DEFINITIONS.contains(&format!("declare function {name}("))
                || crate::DEFINITIONS.contains(&format!("declare function {name}<"));
            if !known {
                wrong.push(format!("{}: {l}", b.at()));
            }
        }
    }
    assert!(seen > 40, "signatures read: {seen}");
    assert!(
        wrong.is_empty(),
        "the docs show signatures umbara.d.luau doesn't declare:\n{}",
        wrong.join("\n")
    );
}

/// A snippet as code that compiles alone: in a function of its own (`self` there, and `...`
/// as a generator's arguments), the classes it adds functions to made first.
fn as_script(b: &Block) -> String {
    if b.is_whole() {
        return format!("--!strict\n{}", b.code);
    }
    let mut classes: Vec<String> = Vec::new();
    for l in b.code.lines() {
        let l = l.trim_start();
        let owner = l
            .strip_prefix("function ")
            .and_then(|f| f.split([':', '.']).next().filter(|o| f.len() > o.len()))
            .or_else(|| {
                let (o, rest) = l.split_once('.')?;
                rest.contains(" = ").then_some(o)
            });
        if let Some(o) = owner
            && o.chars().next().is_some_and(char::is_uppercase)
            && o.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !crate::DEFINITIONS.contains(&format!("declare {o}:"))
            && !b.code.contains(&format!("local {o} "))
            && !classes.iter().any(|c| c == o)
        {
            classes.push(o.to_owned());
        }
    }
    let made: String = classes
        .iter()
        .map(|c| format!("local {c} = GameScript()\n"))
        .collect();
    format!(
        "--!nonstrict\n{made}local function _example(self: any, ...)\n{}\nend\n",
        b.code
    )
}

#[test]
fn every_docs_example_compiles() {
    let mut wrong = Vec::new();
    for b in blocks().iter().filter(|b| !b.is_signatures()) {
        if let Err(e) = crate::compile(as_script(b).as_bytes(), &b.at()) {
            wrong.push(e);
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// luau-lsp's diagnostics that are about the example, not about it being a piece of a
/// script: the locals a snippet uses from the text around it (`hit`, `enemy`) and modules
/// it requires.
fn real_diagnostic(l: &str) -> bool {
    if !(l.contains("Error") || l.contains("Failed")) {
        return false;
    }
    if l.contains("Unknown require") {
        return false;
    }
    if let Some((_, name)) = l.split_once("Unknown global '") {
        return !name.starts_with(|c: char| c.is_lowercase() || c == '_');
    }
    true
}

#[test]
fn docs_examples_type_check() {
    let Some(lsp) = crate::luau_lsp::analyzer() else {
        eprintln!("luau-lsp not found: the docs' examples aren't type-checked");
        return;
    };
    let dir = std::env::temp_dir().join(format!("umbara-docs-luau-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    let defs = dir.join("umbara.d.luau");
    let _ = std::fs::write(&defs, crate::DEFINITIONS);
    let mut files = Vec::new();
    let mut at = std::collections::HashMap::new();
    for (i, b) in blocks()
        .iter()
        .enumerate()
        .filter(|(_, b)| !b.is_signatures())
    {
        let name = format!("example_{i}.luau");
        let _ = std::fs::write(dir.join(&name), as_script(b));
        files.push(dir.join(&name));
        at.insert(name, b.at());
    }
    let out = std::process::Command::new(&lsp)
        .arg("analyze")
        .arg("--platform=standard")
        .arg(format!("--definitions={}", defs.display()))
        .args(&files)
        .output();
    let text = out
        .map(|o| {
            String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
        })
        .unwrap_or_default();
    let mut wrong: Vec<String> = text
        .lines()
        .filter(|l| real_diagnostic(l))
        .map(|l| {
            // example_N.luau(line,col): … → docs/file.md:line (+ its line in the example).
            let file = l.split('(').next().unwrap_or(l);
            let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
            let place = at.get(name).cloned().unwrap_or_else(|| name.to_owned());
            let rest = l.get(file.len()..).unwrap_or("");
            format!("{place} {rest}")
        })
        .collect();
    wrong.dedup();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        wrong.is_empty(),
        "the docs' examples don't type-check:\n{}",
        wrong.join("\n")
    );
}

/// Whole scripts that need their scene (an entity field set, another script, a module or a
/// data file beside them): type-checked above, not run.
pub(crate) const NOT_RUN: &[(&str, &str)] = &[
    (
        "docs/concepts/splines.md:55",
        "its track: an entity with a spline",
    ),
    ("docs/scripting/audio.md:190", "a Car script beside it"),
    ("docs/scripting/data.md:7", "the data file it reads"),
    (
        "docs/scripting/game-script.md:267",
        "the module it requires",
    ),
    ("docs/scripting/navigation.md:37", "the entity it chases"),
    ("docs/scripting/navigation.md:59", "its route's entity"),
];

/// The components whole scripts use on their entity: added before they run.
pub(crate) const ON_THEIR_ENTITY: &[(&str, &str)] = &[
    ("docs/scripting/components.md:126", "Volume"),
    ("docs/scripting/layers-and-log.md:80", "Light"),
    ("docs/scripting/meshes-and-textures.md:13", "Mesh Renderer"),
    ("docs/scripting/meshes-and-textures.md:53", "Mesh Renderer"),
    ("docs/scripting/meshes-and-textures.md:89", "Mesh Renderer"),
    ("docs/scripting/physics.md:386", "Joint"),
];

#[test]
fn whole_scripts_in_the_docs_run() {
    let mut wrong = Vec::new();
    let mut ran = 0;
    for b in blocks().iter().filter(|b| b.is_whole()) {
        if NOT_RUN.iter().any(|(at, _)| *at == b.at()) {
            continue;
        }
        let at = b.at();
        let mut p = Probe::new("docs", &b.code, |scene, e| {
            for (_, name) in ON_THEIR_ENTITY.iter().filter(|(a, _)| *a == at) {
                if let Some(info) = umbara_scene::registry::component_named(name) {
                    info.insert_default(scene.world_mut(), e);
                }
            }
        });
        let mut errors = Vec::new();
        for _ in 0..3 {
            errors.extend(
                p.frame(1.0 / 60.0, &Input::default())
                    .into_iter()
                    .filter(|l| l.starts_with("error: ")),
            );
        }
        ran += 1;
        if let Some(e) = errors.first() {
            wrong.push(format!("{}: {}", b.at(), e.lines().next().unwrap_or(e)));
        }
    }
    assert!(ran > 10, "whole scripts run: {ran}");
    assert!(
        wrong.is_empty(),
        "{} of {ran}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
