//! The script API's contract with the engine, checked for every component at once: what a
//! script reads and sets is what the component has, and what `umbara.d.luau` says a script
//! can use is there, with the type it says. A component (or a field) added later is checked
//! with the others, without a test of its own.

use std::path::{Path, PathBuf};

use bevy_reflect::{PartialReflect, ReflectRef};
use umbara_scene::Scene;
use umbara_scene::components::{ScriptRef, ScriptSlot, Scripts};
use umbara_scene::registry::{ComponentInfo, components};

use crate::{Input, Runtime, ScriptCode};

/// Components scripts don't reach through `get_component`: the entity's own bookkeeping.
const NOT_FOR_SCRIPTS: &[&str] = &["Script", "Prefab Link", "Component Order"];

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("umbara-contract-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    let _ = std::fs::write(&p, text);
    p
}

/// A component's fields: their names, and whether each may be empty (an `Option`).
fn fields(info: &ComponentInfo) -> Vec<(String, bool)> {
    let value = info.default_value();
    let ReflectRef::Struct(s) = value.reflect_ref() else {
        return Vec::new();
    };
    (0..s.field_len())
        .filter_map(|i| {
            let name = s.name_at(i)?;
            let field = s.field_at(i)?;
            // Something or nothing, or an entity (nil when there's none).
            let path = field.reflect_type_path();
            let optional = path.starts_with("core::option::Option") || path.ends_with("EntityId");
            Some((name.to_owned(), optional))
        })
        .collect()
}

/// The fields whose values differ between two of a component.
fn changed(a: &dyn PartialReflect, b: &dyn PartialReflect) -> Vec<String> {
    let (ReflectRef::Struct(a), ReflectRef::Struct(b)) = (a.reflect_ref(), b.reflect_ref()) else {
        return Vec::new();
    };
    (0..a.field_len())
        .filter_map(|i| {
            let name = a.name_at(i)?;
            let (x, y) = (a.field_at(i)?, b.field(name)?);
            (x.reflect_partial_eq(y) != Some(true)).then(|| name.to_owned())
        })
        .collect()
}

/// Runs `code` (a script on an entity "Box" with `info`'s component as it's added) for one
/// frame: what it printed, and the component afterwards.
fn on_component(
    info: &ComponentInfo,
    tag: &str,
    code: &str,
) -> (Vec<String>, Box<dyn bevy_reflect::Reflect>) {
    let dir = temp(tag);
    let path = write(&dir, "Probe.luau", code);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Box", None);
    info.insert_default(scene.world_mut(), e);
    scene.insert(
        e,
        Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new("probe"))],
        },
    );
    let source = move |_: &str| ScriptCode::read(&path, &dir);
    let rt = Runtime::new(&scene, &source);
    let Ok(mut rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    rt.update(&mut scene, 1.0 / 60.0, &Input::default());
    // (A Nav Agent alone is warned to have no navmesh: not what's tested.)
    let logs = rt
        .take_logs()
        .into_iter()
        .filter(|l| !(l.level == crate::Level::Warning && l.text.starts_with("Navigation: ")))
        .map(|l| l.text)
        .collect();
    let mut after = info.default_value();
    info.edit(scene.world(), e, &mut |c| {
        after.apply(c.as_partial_reflect())
    });
    (logs, after)
}

/// The fields a script can't read or set as the component has them, and why. Each is a
/// field the API leaves to something else on purpose; anything not here is a gap.
const FIELD_EXCEPTIONS: &[(&str, &str, &str)] = &[
    // The body's own, in the physics world: its mass from its colliders (none here: 0),
    // its inertia about its axes. Setting either (or the centre of mass) gives the Rigid Body
    // its own, Auto off, as the docs say.
    ("Rigid Body", "mass", "the body's mass in the world"),
    ("Rigid Body", "inertia", "the body's inertia in the world"),
    (
        "Rigid Body",
        "auto_center_of_mass",
        "setting the centre of mass turns it off",
    ),
    (
        "Rigid Body",
        "auto_inertia",
        "setting the inertia turns it off",
    ),
];

/// Every field of every component is read by a script as it is (empty only when it may
/// be), and set back to the same value without an error or a change: the conversions both
/// ways cover every kind of field, and a component's handle (`entity.rigidbody`…) hides none.
#[test]
fn scripts_read_and_set_every_components_fields() {
    let mut gaps = Vec::new();
    for info in components() {
        let name = info.name;
        if NOT_FOR_SCRIPTS.contains(&name) {
            continue;
        }
        let fields = fields(info);
        let list: Vec<String> = fields.iter().map(|(f, _)| format!("{f:?}")).collect();
        let code = format!(
            r#"local P = {{}}
function P:start()
    local c = self.entity:get_component({name:?})
    if c == nil then
        print("no component")
        return
    end
    for _, f in {{ {list} }} do
        local ok, v = pcall(function() return c[f] end)
        local set, err = pcall(function() c[f] = v end)
        print(f .. "|" .. (if ok then type(v) else "read error: " .. tostring(v)) .. "|" .. (if set then "set" else tostring(err)))
    end
end
return P
"#,
            list = list.join(", ")
        );
        let (logs, after) = on_component(info, "fields", &code);
        if logs.first().is_some_and(|l| l == "no component") {
            gaps.push(format!("{name}: get_component({name:?}) is nil"));
            continue;
        }
        for line in &logs {
            let mut parts = line.splitn(3, '|');
            let (Some(field), Some(read), Some(set)) = (parts.next(), parts.next(), parts.next())
            else {
                gaps.push(format!("{name}: {line}"));
                continue;
            };
            if FIELD_EXCEPTIONS
                .iter()
                .any(|(c, f, _)| *c == name && *f == field)
            {
                continue;
            }
            let optional = fields.iter().any(|(f, o)| f == field && *o);
            if read == "nil" && !optional {
                gaps.push(format!("{name}.{field}: reads nil"));
            } else if read.starts_with("read error") {
                gaps.push(format!("{name}.{field}: {read}"));
            }
            if set != "set" {
                gaps.push(format!("{name}.{field}: setting it back fails: {set}"));
            }
        }
        let before = info.default_value();
        for field in changed(before.as_partial_reflect(), after.as_partial_reflect()) {
            if FIELD_EXCEPTIONS
                .iter()
                .any(|(c, f, _)| *c == name && *f == field)
            {
                continue;
            }
            gaps.push(format!(
                "{name}.{field}: set back to what it read, it changed"
            ));
        }
    }
    assert!(gaps.is_empty(), "{} gaps:\n{}", gaps.len(), gaps.join("\n"));
}

fn info(name: &str) -> &'static ComponentInfo {
    let Some(info) = umbara_scene::registry::component_named(name) else {
        unreachable!("no component {name}");
    };
    info
}

/// A component's settings of their own are set in place (`ps.noise.strength = 2`) or from a
/// table naming some of them; lists are read as copies and set again as a whole, each item
/// made like the one it replaces; references by name read and set as their names.
#[test]
fn nested_settings_lists_and_references_reach_scripts() {
    let (logs, after) = on_component(
        info("Particle System"),
        "nested",
        r#"local P = {}
function P:start()
    local ps = self.entity:get_component("Particle System")
    ps.noise.strength = 2
    ps.noise = { frequency = 3, enabled = true }
    print(ps.noise.strength, ps.noise.frequency, ps.noise.enabled)
    print(pcall(function() ps.noise = { nope = 1 } end))
    print(#ps.bursts, pcall(function() ps.bursts = { { time = 1, count = 5 } } end))
    ps.texture = "path:Textures/Spark.png"
    print(ps.texture)
end
return P
"#,
    );
    assert_eq!(logs[0], "2  3  true");
    assert!(
        logs[1].starts_with("false"),
        "an unknown setting: {}",
        logs[1]
    );
    // An empty list has no item to make a new one like.
    assert!(logs[2].starts_with("0  false"), "{}", logs[2]);
    assert_eq!(logs[3], "path:Textures/Spark.png");
    let Some(ps) = after
        .as_any()
        .downcast_ref::<umbara_scene::particles::ParticleSystem>()
    else {
        unreachable!("a particle system");
    };
    assert!((ps.noise.strength - 2.0).abs() < 1e-6 && ps.noise.enabled);

    let (logs, after) = on_component(
        info("Spline"),
        "lists",
        r#"local P = {}
function P:start()
    local sp = self.entity:get_component("Spline")
    local pts = sp.points
    pts[1].position = vector.create(1, 2, 3)
    pts[4] = { position = vector.create(0, 0, 20), tilt = 15 }
    sp.points = pts
    print(#sp.points, sp.points[1].position, sp.points[4].tilt, sp.points[4].width)
end
return P
"#,
    );
    assert_eq!(logs, ["4  1, 2, 3  15  1"]);
    let Some(sp) = after
        .as_any()
        .downcast_ref::<umbara_scene::spline::Spline>()
    else {
        unreachable!("a spline");
    };
    assert_eq!(sp.points[3].position, glam::Vec3::new(0.0, 0.0, 20.0));

    let (logs, _) = on_component(
        info("Animator"),
        "refs",
        r#"local P = {}
function P:start()
    local a = self.entity:get_component("Animator")
    a.controller = "path:Animation/Player.ucontroller"
    print(a.controller)
end
return P
"#,
    );
    assert_eq!(logs, ["path:Animation/Player.ucontroller"]);
}

/// The script types `umbara.d.luau` declares for components' handles, and their components.
const HANDLE_TYPES: &[(&str, &str)] = &[
    ("Transform", "Transform"),
    ("RigidBody", "Rigid Body"),
    ("CharacterController", "Character Controller"),
    ("AudioSource", "Audio Source"),
    ("ParticleEmitter", "Particle System"),
    ("MeshRenderer", "Mesh Renderer"),
    ("Spline", "Spline"),
    ("PostVolume", "Volume"),
    ("WheelCollider", "Wheel Collider"),
    ("NavAgent", "Nav Agent"),
    ("LineRenderer", "Line Renderer"),
    ("TrailRenderer", "Trail Renderer"),
    ("AnimationPlayer", "Animation"),
    ("AnimatorPlayer", "Animator"),
];

/// The properties a declared type has (not its methods), with their types: a table type
/// over several lines counts as a table.
pub(crate) fn declared_properties(defs: &str, ty: &str) -> Vec<(String, String)> {
    let head = format!("declare extern type {ty} with");
    let Some(start) = defs.find(&head) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut lines = defs[start + head.len()..].lines();
    while let Some(line) = lines.next() {
        if line == "end" {
            break;
        }
        let l = line.trim();
        if l.is_empty() || l.starts_with("--") || l.starts_with("function ") {
            continue;
        }
        let Some((name, t)) = l.split_once(':') else {
            continue;
        };
        let t = t.trim();
        // `name: {` … `}` over several lines.
        if t == "{" {
            let mut ty = "{}";
            for inner in lines.by_ref() {
                if inner.starts_with("\t}") {
                    if inner.trim_end().ends_with('?') {
                        ty = "{}?";
                    }
                    break;
                }
            }
            out.push((name.trim().to_owned(), ty.to_owned()));
            continue;
        }
        out.push((name.trim().to_owned(), t.to_owned()));
    }
    out
}

/// Whether a value of Luau type `actual` (`typeof`) fits a declared type.
fn fits(declared: &str, actual: &str) -> bool {
    let mut t = declared.trim();
    let mut optional = false;
    if let Some(inner) = t.strip_suffix('?') {
        optional = true;
        t = inner.trim();
    }
    if let Some(inner) = t.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        t = inner;
    }
    if actual == "nil" {
        return optional;
    }
    if t.starts_with('{') {
        return actual == "table";
    }
    t.split('|').map(str::trim).any(|alt| match alt {
        "number" | "boolean" | "string" | "vector" => alt == actual,
        _ if alt.starts_with('"') => actual == "string",
        _ if alt.starts_with('{') => actual == "table",
        // A named type (an Asset, a Quat, an Entity…): something.
        _ => true,
    })
}

/// What `umbara.d.luau` says each component's handle has is there, with that type; and each
/// of the component's fields is declared (typed scripts can use it).
#[test]
fn declared_handles_match_their_components() {
    let defs = crate::DEFINITIONS;
    let mut gaps = Vec::new();
    for (ty, component) in HANDLE_TYPES {
        let props = declared_properties(defs, ty);
        assert!(
            !props.is_empty(),
            "no `declare extern type {ty}` in umbara.d.luau"
        );
        let info = info(component);
        for (field, _) in fields(info) {
            if !props.iter().any(|(p, _)| *p == field)
                && !UNDECLARED
                    .iter()
                    .any(|(c, f, _)| c == component && *f == field)
            {
                gaps.push(format!(
                    "{ty}.{field}: the component has it, umbara.d.luau doesn't"
                ));
            }
        }
        let list: Vec<String> = props.iter().map(|(p, _)| format!("{p:?}")).collect();
        let code = format!(
            r#"local P = {{}}
function P:start()
    local c = self.entity:get_component({component:?})
    for _, f in {{ {list} }} do
        local ok, v = pcall(function() return c[f] end)
        print(f .. "|" .. (if ok then typeof(v) else "error " .. tostring(v)))
    end
end
return P
"#,
            list = list.join(", ")
        );
        let (logs, _) = on_component(info, "declared", &code);
        for line in logs {
            let Some((name, actual)) = line.split_once('|') else {
                gaps.push(format!("{ty}: {line}"));
                continue;
            };
            let Some((_, declared)) = props.iter().find(|(p, _)| p == name) else {
                continue;
            };
            if !fits(declared, actual) {
                gaps.push(format!(
                    "{ty}.{name}: declared `{declared}`, reads {actual}"
                ));
            }
        }
    }
    assert!(gaps.is_empty(), "{} gaps:\n{}", gaps.len(), gaps.join("\n"));
}

/// Component fields a handle's declared type leaves out on purpose, and why.
const UNDECLARED: &[(&str, &str, &str)] = &[];

/// A field's type as `umbara.d.luau` writes it, from what reflection says of it.
fn luau_type(info: &bevy_reflect::TypeInfo) -> String {
    use bevy_reflect::TypeInfo;
    let path = info.type_path();
    let leaf = |p: &str| -> Option<&'static str> {
        Some(match p {
            "f32" | "f64" | "u8" | "u16" | "u32" | "u64" | "i32" | "usize" => "number",
            "bool" => "boolean",
            "alloc::string::String" => "string",
            _ if p.ends_with("Vec3")
                || p.ends_with("Vec2")
                || p.ends_with("Color")
                || p.ends_with("Rgba")
                || p.ends_with("Quat") =>
            {
                "vector"
            }
            _ if p.ends_with("curves::Curve") => "Curve",
            _ if p.ends_with("curves::Gradient") => "Gradient",
            _ if p.ends_with("EntityId") => "Entity?",
            _ => return None,
        })
    };
    if let Some(t) = leaf(path) {
        return t.to_owned();
    }
    match info {
        TypeInfo::Enum(e) if path.starts_with("core::option::Option") => e
            .variant("Some")
            .and_then(|v| match v {
                bevy_reflect::enums::VariantInfo::Tuple(t) => {
                    t.field_at(0).and_then(|f| f.type_info())
                }
                _ => None,
            })
            .map_or_else(|| "any".to_owned(), |t| format!("{}?", luau_type(t))),
        TypeInfo::Enum(e) => e
            .variant_names()
            .iter()
            .map(|v| format!("{v:?}"))
            .collect::<Vec<_>>()
            .join(" | "),
        TypeInfo::TupleStruct(t) if t.field_len() == 1 => t
            .field_at(0)
            .and_then(|f| f.type_info())
            .map_or_else(|| "any".to_owned(), luau_type),
        TypeInfo::Struct(s) => {
            let fields: Vec<String> = s
                .iter()
                .map(|f| {
                    format!(
                        "{}: {}",
                        f.name(),
                        f.type_info().map_or_else(|| "any".to_owned(), luau_type)
                    )
                })
                .collect();
            format!("{{ {} }}", fields.join(", "))
        }
        TypeInfo::List(l) => format!(
            "{{ {} }}",
            l.item_info().map_or_else(|| "any".to_owned(), luau_type)
        ),
        TypeInfo::Array(a) => format!(
            "{{ {} }}",
            a.item_info().map_or_else(|| "any".to_owned(), luau_type)
        ),
        TypeInfo::Tuple(t) => {
            let items: Vec<String> = t
                .iter()
                .map(|f| f.type_info().map_or_else(|| "any".to_owned(), luau_type))
                .collect();
            if items.windows(2).all(|w| w[0] == w[1]) {
                format!("{{ {} }}", items.first().cloned().unwrap_or_default())
            } else {
                "{ any }".to_owned()
            }
        }
        _ => "any".to_owned(),
    }
}

/// Prints the declarations of the fields `declared_handles_match_their_components` finds
/// missing (to paste into `umbara.d.luau`): `cargo test -p umbara_script --lib
/// print_missing_declarations -- --ignored --nocapture`.
#[test]
#[ignore = "a tool: prints declarations"]
fn print_missing_declarations() {
    let defs = crate::DEFINITIONS;
    for (ty, component) in HANDLE_TYPES {
        let props = declared_properties(defs, ty);
        let value = info(component).default_value();
        let ReflectRef::Struct(s) = value.reflect_ref() else {
            continue;
        };
        let mut missing = Vec::new();
        for i in 0..s.field_len() {
            let (Some(name), Some(field)) = (s.name_at(i), s.field_at(i)) else {
                continue;
            };
            if props.iter().any(|(p, _)| p == name) {
                continue;
            }
            let t = field
                .get_represented_type_info()
                .map_or_else(|| "any".to_owned(), luau_type);
            missing.push(format!("\t{name}: {t}"));
        }
        if !missing.is_empty() {
            println!("== {ty}\n{}", missing.join("\n"));
        }
    }
}

/// The script code in a Rust file's raw strings (`r#"…"#`, `r##"…"##`): the scripts its tests
/// run.
fn raw_strings(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("r#") {
        let after = &rest[i + 1..];
        let hashes = after.len() - after.trim_start_matches('#').len();
        let open = &after[hashes..];
        if !open.starts_with('"') {
            rest = &rest[i + 2..];
            continue;
        }
        let close = format!("\"{}", "#".repeat(hashes));
        let body = &open[1..];
        let Some(end) = body.find(&close) else {
            break;
        };
        out.push(&body[..end]);
        rest = &body[end + close.len()..];
    }
    out
}

/// Every name of the API `umbara.d.luau` declares: `Physics.raycast`, `wait`, and the
/// methods of the types scripts get (`:play`, `:start` for a script's own).
pub(crate) fn api_names(defs: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut table: Option<String> = None;
    let mut methods = false;
    for line in defs.lines() {
        if let Some(rest) = line.strip_prefix("declare function ") {
            if let Some(name) = rest.split(['(', '<']).next() {
                names.push(name.trim().to_owned());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("declare ")
            && let Some((name, t)) = rest.split_once(':')
            && t.trim_start().starts_with('{')
            && !t.contains('}')
        {
            table = Some(name.trim().to_owned());
            continue;
        }
        if line.starts_with("declare extern type ")
            || line.starts_with("export type GameScript = {")
        {
            methods = true;
            continue;
        }
        if line == "}" || line == "end" || line.starts_with("})") {
            table = None;
            methods = false;
            continue;
        }
        let Some(entry) = line.strip_prefix('\t') else {
            continue;
        };
        if entry.starts_with('\t') || entry.starts_with("--") {
            continue;
        }
        if methods {
            // A method (`function play(self)`, or a script's own `update: (self…`).
            let name = entry
                .strip_prefix("function ")
                .and_then(|f| f.split('(').next())
                .or_else(|| entry.split_once(": (self").map(|(n, _)| n));
            // Operators (`__mul`) are run as operators, not by name.
            if let Some(name) = name.map(str::trim).filter(|n| !n.starts_with("__")) {
                names.push(format!(":{name}"));
            }
        } else if let Some(t) = &table
            && let Some((key, _)) = entry.split_once(':')
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            names.push(format!("{t}.{key}"));
        }
    }
    names.sort();
    names.dedup();
    names
}

/// The script code the tests run: the raw strings of the script crate's tests (not the
/// type checks', which only type-check), the runtime's and the command line's.
fn tested_code() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in [
        "crates/umbara_script/src",
        "crates/umbara_runtime/src",
        "crates/umbara_cli/tests",
    ] {
        let mut stack = vec![root.join(dir)];
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    files.push(p);
                }
            }
        }
    }
    let mut code = String::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        let text = match text.find("mod luau_lsp {") {
            Some(i) => &text[..i],
            None => &text[..],
        };
        for s in raw_strings(text) {
            code.push_str(s);
            code.push('\n');
        }
    }
    code
}

/// Whether `code` uses an API name: `Physics.raycast` as written; a method as `:play(`, or a
/// script's own (`update`) as `function X:update(`.
fn used(code: &str, name: &str) -> bool {
    // Every setting of these, but an asset (an HDRI): `api_tests` changes each declared one.
    for table in ["Lighting", "Graphics"] {
        if let Some(key) = name.strip_prefix(table).and_then(|n| n.strip_prefix('.'))
            && crate::api_tests::generated_settings(table)
                .iter()
                .any(|k| k == key)
        {
            return true;
        }
    }
    match name.strip_prefix(':') {
        Some(m) => code.contains(&format!(":{m}(")),
        None => code.contains(name),
    }
}

/// The API names no test runs yet. It may only shrink: a name added to the API comes with a
/// test, and a name a test now runs leaves the list.
const UNTESTED: &str = include_str!("api_untested.txt");

/// Every name of the API is run by a test, but those listed in `api_untested.txt`.
#[test]
fn every_api_name_is_run_by_a_test() {
    let code = tested_code();
    let untested: Vec<&str> = UNTESTED
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let names = api_names(crate::DEFINITIONS);
    assert!(names.len() > 200, "the API's names: {}", names.len());
    let missing: Vec<&String> = names
        .iter()
        .filter(|n| !used(&code, n) && !untested.contains(&n.as_str()))
        .collect();
    let now_tested: Vec<&&str> = untested
        .iter()
        .filter(|n| used(&code, n) || !names.iter().any(|x| x == *n))
        .collect();
    assert!(
        missing.is_empty() && now_tested.is_empty(),
        "No test runs these (add one): {missing:?}\nThese are run now, or gone (take them out of api_untested.txt): {now_tested:?}"
    );
}

/// Writes `api_untested.txt` afresh: `cargo test -p umbara_script --lib write_untested_api
/// -- --ignored`.
#[test]
#[ignore = "a tool: writes api_untested.txt"]
fn write_untested_api() {
    let code = tested_code();
    let names = api_names(crate::DEFINITIONS);
    let untested: Vec<&String> = names.iter().filter(|n| !used(&code, n)).collect();
    let mut text = String::from(
        "# The script API's names no test runs yet (see contract.rs). Only ever shorter.\n",
    );
    for n in untested {
        text.push_str(n);
        text.push('\n');
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/api_untested.txt");
    let _ = std::fs::write(path, text);
}
