use std::path::{Path, PathBuf};

use super::catalog::catalog;
use super::convert::convert;
use super::layout::size;
use super::*;
use crate::Input;
use crate::api_tests::Probe;
use crate::docs_examples::{NOT_RUN, ON_THEIR_ENTITY, blocks};

fn converted(src: &str) -> convert::Converted {
    match convert(src) {
        Ok(c) => c,
        Err(e) => unreachable!("{e}\n{src}"),
    }
}

fn compiled(g: &ScriptGraph, name: &str) -> String {
    match g.compile(name) {
        Ok(c) => c.code,
        Err(e) => unreachable!("{e:?}\n{}", g.to_ron().unwrap_or_default()),
    }
}

/// Runs a script a few frames: what it logged.
fn run(tag: &str, code: &str, at: &str) -> Vec<String> {
    let mut p = Probe::new(tag, code, |scene, e| {
        for (_, name) in ON_THEIR_ENTITY.iter().filter(|(a, _)| *a == at) {
            if let Some(info) = umbara_scene::registry::component_named(name) {
                info.insert_default(scene.world_mut(), e);
            }
        }
    });
    let mut logs = Vec::new();
    for _ in 0..3 {
        logs.extend(p.frame(1.0 / 60.0, &Input::default()));
    }
    logs
}

#[test]
fn a_graph_made_by_hand_compiles() {
    let mut g = ScriptGraph::default();
    g.fields.push(Field {
        name: "speed".into(),
        ty: "number".into(),
        default: "5".into(),
    });
    let update = g.add("event:update", [0.0, 0.0]);
    let rotate = g.add("method:Transform.rotate", [300.0, 0.0]);
    let transform = g.add("get:self.transform", [0.0, 100.0]);
    let speed = g.add("getfield", [0.0, 200.0]);
    let mul = g.add("op:mul", [150.0, 200.0]);
    if let Some(n) = g.node_mut(speed) {
        n.values.insert("name".into(), "speed".into());
        n.values.insert("type".into(), "number".into());
    }
    let ok = [
        g.connect(update, "out", rotate, "in"),
        g.connect(transform, "transform", rotate, "target"),
        g.connect(speed, "value", mul, "a"),
        g.connect(update, "dt", mul, "b"),
    ];
    assert!(ok.iter().all(Result::is_ok), "{ok:?}");
    if let Some(n) = g.node_mut(rotate) {
        n.values
            .insert("degrees".into(), "vector.create(0, 1, 0)".into());
    }
    // The axis is a vector, its angle the product.
    let pins = g.node(rotate).and_then(Node::pins).map(|p| p.inputs);
    let names: Vec<String> = pins
        .unwrap_or_default()
        .iter()
        .map(|p| p.name.clone())
        .collect();
    assert!(names.contains(&"degrees".to_owned()), "{names:?}");
    let code = compiled(&g, "Spinner");
    assert!(code.contains("local Spinner = GameScript()"), "{code}");
    assert!(code.contains("Spinner.speed = 5"), "{code}");
    assert!(code.contains("function Spinner:update(dt)"), "{code}");
    assert!(code.contains("self.transform:rotate("), "{code}");
    assert!(code.trim_end().ends_with("return Spinner"), "{code}");
    assert!(crate::compile(code.as_bytes(), "Spinner").is_ok(), "{code}");
}

#[test]
fn links_are_checked() {
    let mut g = ScriptGraph::default();
    let update = g.add("event:update", [0.0, 0.0]);
    let print = g.add("call:print", [200.0, 0.0]);
    let add = g.add("op:add", [0.0, 100.0]);
    let len = g.add("op:len", [0.0, 200.0]);
    assert!(g.connect(update, "out", print, "in").is_ok());
    // A flow into a value, a value into a flow.
    assert!(g.connect(update, "out", add, "a").is_err());
    assert!(g.connect(update, "dt", print, "in").is_err());
    // A number into text that wants a boolean: no; values in a circle: no.
    let branch = g.add("branch", [400.0, 0.0]);
    assert!(g.connect(len, "result", branch, "condition").is_err());
    assert!(g.connect(add, "result", len, "a").is_ok());
    assert!(g.connect(len, "result", add, "a").is_err(), "a loop");
    // A value input takes one link: the newer wins.
    assert!(g.connect(update, "dt", add, "b").is_ok());
    assert!(
        g.connect(len, "result", add, "b").is_err()
            || g.links
                .iter()
                .filter(|l| l.to == add && l.input == "b")
                .count()
                == 1
    );
    // A flow output leads one way.
    assert!(g.connect(update, "out", branch, "in").is_ok());
    assert_eq!(
        g.links
            .iter()
            .filter(|l| l.from == update && l.out == "out")
            .count(),
        1
    );
}

#[test]
fn what_cant_compile_says_which_node() {
    let mut g = ScriptGraph::default();
    let start = g.add("event:start", [0.0, 0.0]);
    let branch = g.add("branch", [200.0, 0.0]);
    let bad = g.add("nothing:like_this", [0.0, 300.0]);
    assert!(g.connect(start, "out", branch, "in").is_ok());
    let Err(errors) = g.compile("Broken") else {
        unreachable!()
    };
    assert!(
        errors
            .iter()
            .any(|e| e.node == branch && e.message.contains("condition")),
        "{errors:?}"
    );
    assert!(errors.iter().any(|e| e.node == bad), "{errors:?}");
}

#[test]
fn flow_shapes_compile() {
    // A loop, a branch with both ways and a shared tail, a sequence.
    let src = r#"
local Counter = GameScript()
Counter.limit = 3

function Counter:start()
    local total = 0
    for i = 1, self.limit do
        if i % 2 == 0 then
            total += i
        else
            total -= 1
        end
    end
    while total > 10 do
        total -= 10
    end
    for _, name in { "a", "b" } do
        print(name)
    end
    print("total", total)
end

return Counter
"#;
    let c = converted(src);
    let code = compiled(&c.graph, "Counter");
    assert!(code.contains("for i = 1, self.limit do"), "{code}");
    assert!(code.contains("if ((i % 2) == 0) then"), "{code}");
    assert!(code.contains("else"), "{code}");
    assert!(code.contains("while (total > 10) do"), "{code}");
    assert!(code.contains("for _, name in"), "{code}");
    let a = run("vs-shapes-a", src, "");
    let b = run("vs-shapes-b", &code, "");
    assert_eq!(a, b, "{code}");
    assert!(a.iter().any(|l| l.contains("total")), "{a:?}");
}

#[test]
fn a_script_is_converted_to_typed_nodes() {
    let src = r#"--!strict
local Chaser = GameScript()
Chaser.target = Entity
Chaser.catch_distance = 1.2

-- Follows its target.
function Chaser:update(dt: number)
    local target = self.target :: Entity
    local p = target.transform.world_position
    self.agent.destination = p
    if vector.magnitude(p - self.transform.world_position) < self.catch_distance then
        print("caught!")
        self.agent:stop()
    end
end

return Chaser
"#;
    let c = converted(src);
    let g = &c.graph;
    assert_eq!(c.as_code, 0, "{}", g.to_ron().unwrap_or_default());
    assert_eq!(g.fields.len(), 2);
    assert_eq!(g.fields[0].ty, "Entity");
    assert_eq!(g.fields[1].ty, "number");
    let kinds: Vec<&str> = g.nodes.iter().map(|n| n.kind.as_str()).collect();
    for k in [
        "event:update",
        "get:Entity.transform",
        "get:Transform.world_position",
        "set:NavAgent.destination",
        "call:vector.magnitude",
        "op:lt",
        "branch",
        "call:print",
        "method:NavAgent.stop",
    ] {
        assert!(kinds.contains(&k), "{k} in {kinds:?}");
    }
    let Some(update) = g.nodes.iter().find(|n| n.kind == "event:update") else {
        unreachable!()
    };
    assert_eq!(update.comment, "Follows its target.");
    let code = compiled(g, "Chaser");
    assert!(
        code.contains("-- Follows its target.") || code.contains("Follows its target"),
        "{code}"
    );
    assert!(crate::compile(code.as_bytes(), "Chaser").is_ok(), "{code}");
}

#[test]
fn what_has_no_node_is_kept_as_code() {
    let src = r#"
local Helper = require("./helper")
local Thing = GameScript()

local function twice(x)
    return x * 2
end

function Thing:start()
    local list = { 1, 2, 3 }
    table.sort(list, function(a, b) return a > b end)
    repeat
        list[1] -= 1
    until list[1] < 0
    print(twice(#list), `{#list} items`)
end

function Thing:pick(a: number, b: number): number
    return if a > b then a else b
end

return Thing
"#;
    let c = converted(src);
    let g = &c.graph;
    assert!(g.header.contains("require"), "{}", g.header);
    assert!(g.after.contains("local function twice"), "{}", g.after);
    assert!(
        c.as_code >= 2,
        "the table, the function, the repeat: {}",
        c.as_code
    );
    assert!(
        g.nodes
            .iter()
            .any(|n| n.kind == "function" && n.value("name") == Some("pick"))
    );
    assert!(g.nodes.iter().any(|n| n.kind == "select"));
    assert!(
        g.nodes
            .iter()
            .any(|n| n.kind == "callany" && n.value("name") == Some("twice"))
    );
    let code = compiled(g, "Thing");
    assert!(code.contains("repeat"), "{code}");
    assert!(code.contains("function Thing:pick(a, b)"), "{code}");
    assert!(crate::compile(code.as_bytes(), "Thing").is_ok(), "{code}");
}

#[test]
fn calls_that_do_things_run_once_and_in_order() {
    let src = r#"
local Order = GameScript()

function Order:note(s: string): string
    print(s)
    return s
end

function Order:start()
    local a = self:note("one") .. self:note("two")
    if self:note("three") == "three" then
        print(a)
    elseif self:note("four") then
        print("no")
    end
    local x = false and self:note("never")
    print(x)
end

return Order
"#;
    let c = converted(src);
    let code = compiled(&c.graph, "Order");
    let a = run("vs-order-a", src, "");
    let b = run("vs-order-b", &code, "");
    assert_eq!(a, b, "{code}");
    assert!(a.iter().all(|l| !l.contains("never")), "{a:?}");
}

#[test]
fn a_converted_graph_is_laid_out_without_overlaps() {
    let src = r#"
local Patrol = GameScript()
Patrol.route = Entity
Patrol.wait = 1.5

function Patrol:start()
    self._points = {}
    for _, child in (self.route :: Entity).children do
        table.insert(self._points, child.transform.world_position)
    end
    self._next = 1
    self._waited = 0
    self.agent.destination = self._points[1]
end

function Patrol:update(dt: number)
    if #self._points == 0 or not self.agent.arrived then
        return
    end
    self._waited += dt
    if self._waited >= self.wait then
        self._waited = 0
        self._next = self._next % #self._points + 1
        self.agent.destination = self._points[self._next]
    end
end

return Patrol
"#;
    let c = converted(src);
    let g = &c.graph;
    assert_eq!(c.as_code, 0, "{}", g.to_ron().unwrap_or_default());
    let boxes: Vec<(u32, [f32; 4])> = g
        .nodes
        .iter()
        .map(|n| {
            let [w, h] = size(n);
            let top = n.pos[1] - layout::note_height(n);
            (n.id, [n.pos[0], top, n.pos[0] + w, n.pos[1] + h])
        })
        .collect();
    for (i, (a, ra)) in boxes.iter().enumerate() {
        for (b, rb) in &boxes[i + 1..] {
            let apart = ra[2] <= rb[0] || rb[2] <= ra[0] || ra[3] <= rb[1] || rb[3] <= ra[1];
            assert!(apart, "{a} {ra:?} and {b} {rb:?} overlap");
        }
    }
    // Each flow goes left to right or down: never back up and left of where it came from.
    for l in &g.links {
        let (Some(a), Some(b)) = (g.node(l.from), g.node(l.to)) else {
            unreachable!()
        };
        let flow = a.pins().is_some_and(|p| p.flows.contains(&l.out));
        if flow {
            assert!(b.pos[0] > a.pos[0], "{} → {}", a.title(), b.title());
        } else {
            assert!(
                a.pos[0] < b.pos[0],
                "{} feeds {}: from its left",
                a.title(),
                b.title()
            );
        }
    }
    // And it saves and loads as it was.
    let Ok(text) = g.to_ron() else { unreachable!() };
    assert!(is_graph(&text));
    assert_eq!(ScriptGraph::from_ron(&text).as_ref(), Ok(g));
}

/// Every whole script in the docs, converted: it compiles, and runs as the script does
/// (logging the same).
#[test]
fn the_docs_scripts_convert_and_run_the_same() {
    let mut wrong = Vec::new();
    let mut ran = 0;
    let (mut nodes, mut code) = (0, 0);
    for (i, b) in blocks().iter().enumerate().filter(|(_, b)| b.is_whole()) {
        let at = b.at();
        let c = match convert(&b.code) {
            Ok(c) => c,
            // A module.
            Err(e) if e.contains("isn't a game script") => continue,
            Err(e) => {
                wrong.push(format!("{at}: {e}"));
                continue;
            }
        };
        nodes += c.graph.nodes.len();
        code += c.as_code;
        let luau = match c.graph.compile("Probe") {
            Ok(l) => l.code,
            Err(e) => {
                wrong.push(format!("{at}: {e:?}"));
                continue;
            }
        };
        if let Err(e) = crate::compile(luau.as_bytes(), &at) {
            wrong.push(format!("{at}: {e}\n{luau}"));
            continue;
        }
        if NOT_RUN.iter().any(|(a, _)| *a == at) {
            continue;
        }
        let a = run(&format!("vs-docs-a{i}"), &b.code, &at);
        let g = run(&format!("vs-docs-g{i}"), &luau, &at);
        ran += 1;
        if a != g {
            wrong.push(format!("{at}: logs\n{a:?}\n{g:?}\n{luau}"));
        }
    }
    eprintln!("{ran} run; {nodes} nodes, {code} kept as code");
    assert!(ran > 10, "{ran}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The scripts of the games beside the engine (if they're there): each converts and
/// compiles.
#[test]
fn the_games_scripts_convert() {
    let games = std::env::var_os("UMBARA_GAMES")
        .map(PathBuf::from)
        .or_else(|| {
            let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
            Some(Path::new(&home).join("Documents").join("Umbara Projects"))
        });
    let Some(games) = games.filter(|g| g.is_dir()) else {
        eprintln!("no games: their scripts aren't converted");
        return;
    };
    let mut files = Vec::new();
    luau_files(&games, &mut files, 0);
    let mut wrong = Vec::new();
    let (mut scripts, mut nodes, mut code) = (0, 0, 0);
    for f in files {
        let Ok(src) = std::fs::read_to_string(&f) else {
            continue;
        };
        if !src.contains("GameScript()") {
            continue;
        }
        let c = match convert(&src) {
            Ok(c) => c,
            Err(e) if e.contains("isn't a game script") => continue,
            Err(e) => {
                wrong.push(format!("{}: {e}", f.display()));
                continue;
            }
        };
        scripts += 1;
        nodes += c.graph.nodes.len();
        code += c.as_code;
        match c.graph.compile("Script") {
            Ok(l) => {
                if let Err(e) = crate::compile(l.code.as_bytes(), &f.display().to_string()) {
                    wrong.push(format!("{}: {e}", f.display()));
                }
            }
            Err(e) => wrong.push(format!("{}: {e:?}", f.display())),
        }
    }
    eprintln!("{scripts} scripts: {nodes} nodes, {code} kept as code");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn luau_files(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if p.is_dir() {
            if depth < 6 && !name.starts_with('.') && name != "Library" && name != "Build" {
                luau_files(&p, out, depth + 1);
            }
        } else if p.extension().is_some_and(|x| x == "luau") {
            out.push(p);
        }
    }
}

/// Every function of the API has a node, so a graph can do what a script can: read from the
/// declarations on their own, not as the catalog reads them.
#[test]
fn every_api_function_has_a_node() {
    let c = catalog();
    let mut missing = Vec::new();
    let mut checked = 0;
    let mut owner: Option<(String, bool)> = None;
    for line in crate::DEFINITIONS.lines() {
        if let Some(rest) = line.strip_prefix("declare extern type ") {
            owner = rest.split_whitespace().next().map(|t| (t.to_owned(), true));
            continue;
        }
        if let Some(rest) = line.strip_prefix("declare function ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let generic = rest[name.len()..].starts_with('<');
            if !generic && !catalog::SKIPPED.contains(&name.as_str()) {
                checked += 1;
                if c.get(&format!("call:{name}")).is_none() {
                    missing.push(format!("call:{name}"));
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("declare ")
            && let Some((t, ty)) = rest.split_once(':')
            && ty.trim() == "{"
        {
            owner = Some((t.trim().to_owned(), false));
            continue;
        }
        if line == "end" || line == "}" {
            owner = None;
            continue;
        }
        let Some((t, method)) = &owner else {
            continue;
        };
        let Some(member) = line.strip_prefix('\t') else {
            continue;
        };
        let key = if *method {
            member
                .strip_prefix("function ")
                .and_then(|r| r.split_once("(self"))
                // Operators (`__mul`) are the operator nodes.
                .filter(|(n, _)| !n.starts_with("__"))
                .map(|(n, _)| format!("method:{t}.{n}"))
        } else {
            member
                .split_once(": (")
                .filter(|(n, _)| n.chars().all(|c| c.is_alphanumeric() || c == '_'))
                .map(|(n, _)| format!("call:{t}.{n}"))
        };
        if let Some(key) = key {
            checked += 1;
            if c.get(&key).is_none() {
                missing.push(key);
            }
        }
    }
    assert!(checked > 300, "{checked}");
    assert!(
        missing.is_empty(),
        "no node for:
{}",
        missing.join(
            "
"
        )
    );
}

/// A call's argument named `target` (`Maths.move_towards(current, target, max_delta)`) is
/// an argument, not what it's called on: it was left out of the call.
#[test]
fn arguments_named_target_are_passed() {
    let src = r#"--!strict
local Mover = GameScript()

function Mover:start()
    print(Maths.move_towards(1, 5, 2))
end

return Mover
"#;
    let c = converted(src);
    let g = &c.graph;
    assert!(g.nodes.iter().any(|n| n.kind == "call:Maths.move_towards"));
    let code = compiled(g, "Mover");
    assert!(code.contains("Maths.move_towards(1, 5, 2)"), "{code}");
    assert_eq!(run("visual-target", &code, ""), ["3"]);
}
