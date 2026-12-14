//! The runtime across scene changes and at its edges: the same scene loaded again, callbacks
//! and their owners, coroutines' waits, values that aren't numbers, scripts removed by name,
//! the time budget of each call.

use std::path::{Path, PathBuf};

use umbara_scene::components::{Animation, EntityId, ScriptRef, ScriptSlot, Scripts, UiEffects};
use umbara_scene::{Entity, Scene};

use crate::{Input, Level, Runtime, ScriptCode};

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("umbara-runtime-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    let _ = std::fs::write(&p, text);
    p
}

fn texts(rt: &mut Runtime) -> Vec<String> {
    rt.take_logs().into_iter().map(|l| l.text).collect()
}

fn count(lines: &[String], text: &str) -> usize {
    lines.iter().filter(|l| l.as_str() == text).count()
}

/// A script source reading `<guid>.luau` from `dir`.
fn source(dir: &Path) -> impl Fn(&str) -> Result<ScriptCode, String> + use<> {
    let dir = dir.to_owned();
    move |guid: &str| ScriptCode::read(&dir.join(format!("{guid}.luau")), &dir)
}

fn with_script(scene: &mut Scene, name: &str, script: &str) -> Entity {
    let e = scene.spawn(name, None);
    scene.insert(
        e,
        Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new(script))],
        },
    );
    e
}

/// A scene with one entity running `code` (its script named "Probe"), and its runtime.
fn probe(tag: &str, code: &str) -> (Scene, Entity, Runtime) {
    let dir = temp(tag);
    write(&dir, "Probe.luau", code);
    let mut scene = Scene::new("t");
    let e = with_script(&mut scene, "Box", "Probe");
    let rt = Runtime::new(&scene, &source(&dir));
    let Ok(rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    (scene, e, rt)
}

fn held(keys: &[&str]) -> Input {
    let mut i = Input::default();
    for k in keys {
        i.down.insert((*k).to_owned());
    }
    i
}

fn pressed(keys: &[&str]) -> Input {
    let mut i = held(keys);
    for k in keys {
        i.pressed.insert((*k).to_owned());
    }
    i
}

/// The same scene loaded again (`Scene.load` of the scene playing): its entities come back
/// with the ids they had. Nothing of the last one's reaches them: its pending destroys, its
/// animations' playheads, its scripts' input callbacks, the functions its interface was made
/// with. What lived on (`dont_destroy`) and the scene's own copy of it are both there, each
/// with its own id, and both their scripts run. A key held through the change isn't pressed
/// again.
#[test]
fn the_same_scene_loaded_again_starts_afresh() {
    let dir = temp("reload");
    write(
        &dir,
        "keeper.luau",
        r#"local K = GameScript()
function K:start()
    Scene.dont_destroy(self.entity)
    print("keeper start")
    self:on_input("Jump", function(me) print("keeper jump") end)
end
return K
"#,
    );
    write(
        &dir,
        "bomb.luau",
        r#"local B = GameScript()
function B:start()
    print("bomb start")
    self.entity:destroy(2)
    self:on_input("Jump", function(me) print("bomb jump") end)
    local canvas = UI.canvas()
    UI.button(canvas, { name = "Fuse", on_click = function() print("fuse clicked") end })
end
function B:update()
    if Input.pressed("Jump") then
        print("bomb pressed")
    end
end
function B:on_destroy()
    print("bomb destroyed")
end
return B
"#,
    );
    let mut level = Scene::new("Level");
    with_script(&mut level, "Keeper", "keeper");
    let bomb = with_script(&mut level, "Bomb", "bomb");
    level.insert(bomb, Animation::default());
    let data = level.to_data();
    let source = source(&dir);
    let mut scene = Scene::from_data("Level", &data);
    let rt = Runtime::new(&scene, &source);
    let Ok(mut rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    let none = Input::default();
    rt.update(&mut scene, 0.1, &none);
    let id_of = |s: &Scene, n: &str| s.find(n).map(|e| s.id(e)).unwrap_or_default();
    let (bomb_id, keeper_id, fuse) = (
        id_of(&scene, "Bomb"),
        id_of(&scene, "Keeper"),
        id_of(&scene, "Fuse"),
    );
    assert!(rt.anims.borrow().heads.contains_key(&bomb_id));
    rt.update(&mut scene, 0.1, &pressed(&["space"]));
    let logs = texts(&mut rt);
    assert_eq!(count(&logs, "bomb jump"), 1, "{logs:?}");
    assert_eq!(count(&logs, "bomb pressed"), 1, "{logs:?}");

    // Scene.load("Level"), the jump key still held.
    rt.change_scene(&mut scene, Scene::from_data("Level", &data), &source);
    assert_eq!(id_of(&scene, "Bomb"), bomb_id, "the same ids");
    assert!(
        !rt.anims.borrow().heads.contains_key(&bomb_id),
        "the last bomb's playhead stayed behind"
    );
    assert!(
        rt.destroy.borrow().is_empty(),
        "the last bomb's destroy stayed behind"
    );
    rt.update(&mut scene, 0.1, &held(&["space"]));
    let logs = texts(&mut rt);
    assert_eq!(count(&logs, "bomb destroyed"), 1, "the last one: {logs:?}");
    assert_eq!(
        count(&logs, "keeper start"),
        1,
        "the scene's own keeper: {logs:?}"
    );
    assert_eq!(count(&logs, "bomb start"), 1, "{logs:?}");
    assert_eq!(
        count(&logs, "bomb pressed"),
        0,
        "held, not pressed again: {logs:?}"
    );
    assert_eq!(count(&logs, "keeper jump"), 0, "{logs:?}");
    let keepers: Vec<Entity> = scene
        .walk()
        .into_iter()
        .filter(|&e| scene.name(e) == "Keeper")
        .collect();
    assert_eq!(keepers.len(), 2);
    for &k in &keepers {
        assert_eq!(scene.entity(scene.id(k)), Some(k), "found by its id");
    }
    assert!(
        scene.entity(keeper_id).is_some(),
        "what lived on keeps its id"
    );
    assert_eq!(rt.instance_count(), 3, "both keepers and the new bomb");

    // Past when the last bomb was to go off: this one (started later) is still there.
    rt.update(&mut scene, 1.85, &held(&["space"]));
    assert!(scene.find("Bomb").is_some(), "{:?}", texts(&mut rt));
    // Jump again: each live script hears it once.
    rt.update(&mut scene, 0.01, &none);
    rt.update(&mut scene, 0.01, &pressed(&["space"]));
    let logs = texts(&mut rt);
    assert_eq!(count(&logs, "keeper jump"), 2, "{logs:?}");
    assert_eq!(count(&logs, "bomb jump"), 1, "{logs:?}");
    assert_eq!(count(&logs, "bomb pressed"), 1, "{logs:?}");
    // The last scene's button is gone, and what it was made with.
    rt.click(fuse);
    rt.update(&mut scene, 0.01, &none);
    assert_eq!(count(&texts(&mut rt), "fuse clicked"), 0);
    // This bomb goes off when it should.
    rt.update(&mut scene, 0.2, &none);
    assert_eq!(count(&texts(&mut rt), "bomb destroyed"), 1);
    assert!(scene.find("Bomb").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Input.on's callback gets a 2D action's value as a vector, even along x; its listener
/// stops it, and a script's own (self:on_input) too.
#[test]
fn input_callbacks_get_the_actions_kind_and_stop() {
    let (mut scene, _, mut rt) = probe(
        "input-on",
        r#"local P = GameScript()
function P:start()
    Input.on("Move", function(v) print("move", typeof(v), v.x) end, "started")
    self.jump = Input.on("Jump", function(v) print("jump", typeof(v)) end)
    self.mine = self:on_input("Jump", function(me) print("mine") end)
    print(self.jump.action, self.mine.phase)
end
function P:update()
    if Input.pressed("Jump") then
        self.jump:stop()
        self.mine:stop()
    end
end
return P
"#,
    );
    rt.update(&mut scene, 0.1, &Input::default());
    assert_eq!(texts(&mut rt), ["Jump  performed"]);
    rt.update(&mut scene, 0.1, &held(&["d"]));
    assert_eq!(texts(&mut rt), ["move  vector  1"]);
    rt.update(&mut scene, 0.1, &pressed(&["space"]));
    assert_eq!(texts(&mut rt), ["jump  number", "mine"]);
    rt.update(&mut scene, 0.1, &Input::default());
    rt.update(&mut scene, 0.1, &pressed(&["space"]));
    assert!(texts(&mut rt).is_empty(), "stopped");
}

/// A wait for a negative time or NaN is no wait (the coroutine goes on the next frame), and
/// stopping every coroutine from inside one stops those after it the same frame.
#[test]
fn odd_waits_end_and_stopping_all_stops_all() {
    let (mut scene, _, mut rt) = probe(
        "waits",
        r#"local P = GameScript()
function P:start()
    self:start_coroutine(function()
        wait(-1)
        print("negative")
        wait(0 / 0)
        print("nan")
        wait_realtime(-2)
        print("negative real")
        wait_frames(-3)
        print("negative frames")
        wait_frames(0 / 0)
        print("nan frames")
    end)
end
return P
"#,
    );
    for _ in 0..8 {
        rt.update(&mut scene, 0.1, &Input::default());
    }
    assert_eq!(
        texts(&mut rt),
        [
            "negative",
            "nan",
            "negative real",
            "negative frames",
            "nan frames"
        ]
    );
    let (mut scene, _, mut rt) = probe(
        "stop-all",
        r#"local P = GameScript()
function P:start()
    self:start_coroutine(function()
        wait_frames(1)
        print("first")
        self:stop_all_coroutines()
        wait_frames(1)
        print("first again")
    end)
    self:start_coroutine(function()
        wait_frames(1)
        print("second")
    end)
end
return P
"#,
    );
    for _ in 0..4 {
        rt.update(&mut scene, 0.1, &Input::default());
    }
    assert_eq!(texts(&mut rt), ["first"]);
}

/// A script removed by its name (`remove_component("Probe")`) hears on_disable and
/// on_destroy at the frame's end and runs no more; its slot is emptied, the slots after it
/// keep their places, and get_component no longer finds it.
#[test]
fn scripts_are_removed_by_name() {
    let (mut scene, e, mut rt) = probe(
        "remove-script",
        r#"local P = GameScript()
function P:update()
    self.n = (self.n or 0) + 1
    print("update", self.n, self.enabled)
    if self.n == 2 then
        self.entity:remove_component("Probe")
        print("found", self.entity:get_component("Probe") ~= nil, self.enabled)
    end
end
function P:on_disable()
    print("disabled")
end
function P:on_destroy()
    print("destroyed")
end
return P
"#,
    );
    for _ in 0..4 {
        rt.update(&mut scene, 0.1, &Input::default());
    }
    assert_eq!(
        texts(&mut rt),
        [
            "update  1  true",
            "update  2  true",
            "found  false  false",
            "disabled",
            "destroyed"
        ]
    );
    let slots = scene.get::<Scripts>(e).map(|s| s.slots).unwrap_or_default();
    assert_eq!(slots.len(), 1);
    assert!(slots[0].script.is_none());
    assert_eq!(rt.instance_count(), 0);
}

/// The controls a script makes take `effects`, as images and texts do.
#[test]
fn controls_made_by_scripts_take_effects() {
    let (mut scene, _, mut rt) = probe(
        "control-effects",
        r#"local P = GameScript()
function P:start()
    local canvas = UI.canvas()
    local fx = { shadow = true }
    UI.button(canvas, { name = "B", text = "Go", effects = fx })
    UI.toggle(canvas, { name = "T", effects = fx })
    UI.slider(canvas, { name = "S", effects = fx })
    UI.dropdown(canvas, { name = "D", options = { "A" }, effects = fx })
end
return P
"#,
    );
    rt.update(&mut scene, 0.1, &Input::default());
    assert!(texts(&mut rt).is_empty());
    for name in ["B", "T", "S", "D"] {
        let fx = scene.find(name).and_then(|e| scene.get::<UiEffects>(e));
        assert!(fx.is_some_and(|f| f.shadow), "{name}");
    }
}

/// A load over time replaced the same frame by another scene ends, with an error saying so;
/// loads that ended long ago are forgotten by the engine, and read as they ended.
#[test]
fn replaced_and_old_scene_loads_end() {
    let (mut scene, _, mut rt) = probe(
        "load-replaced",
        r#"local P = GameScript()
function P:start()
    self.op = Scene.load_async("A")
    Scene.load("B")
    print(self.op.is_done, self.op.error)
    self.first = Scene.load_async("Extra", true)
end
function P:update()
    if Input.key_pressed("space") then
        for i = 1, 100 do
            Scene.load_async("Extra", true)
        end
    end
    print(self.first.is_done, self.first.progress, self.op.error)
end
return P
"#,
    );
    rt.update(&mut scene, 0.1, &Input::default());
    let requests = rt.take_scene_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].name, "B");
    let Some(first) = requests[1].op else {
        unreachable!("a load over time")
    };
    rt.finish_load(first, None);
    rt.update(&mut scene, 0.1, &pressed(&["space"]));
    for r in rt.take_scene_requests() {
        if let Some(op) = r.op {
            rt.finish_load(op, None);
        }
    }
    assert!(rt.scenes.borrow().ops.len() <= 64, "old ones forgotten");
    assert!(!rt.scenes.borrow().ops.contains_key(&first));
    rt.update(&mut scene, 0.1, &Input::default());
    assert_eq!(
        texts(&mut rt),
        [
            "true  another scene was loaded instead (B)",
            "false  0  another scene was loaded instead (B)",
            "true  1  another scene was loaded instead (B)",
            "true  1  another scene was loaded instead (B)"
        ]
    );
}

/// Time's scale and fixed step, and transforms, refuse values that aren't finite numbers
/// (with a warning, once): they stay as they were.
#[test]
fn non_finite_values_are_refused() {
    let (mut scene, e, mut rt) = probe(
        "not-finite",
        r#"local P = GameScript()
function P:update()
    Time.time_scale = 0 / 0
    Time.time_scale = math.huge
    Time.fixed_dt = 0 / 0
    print(Time.time_scale, Time.fixed_dt)
    self.transform.position = vector.create(0 / 0, 0, 0)
    self.transform.scale = vector.create(1, math.huge, 1)
    self.transform.world_position = vector.create(0, -math.huge, 0)
    self.transform:translate(vector.create(math.huge, 0, 0))
    self.transform:rotate(vector.create(0 / 0, 0, 0))
    self.transform:look_at(vector.create(0 / 0, 0, 0))
    print(self.transform.position, self.transform.scale)
end
return P
"#,
    );
    rt.update(&mut scene, 0.1, &Input::default());
    rt.update(&mut scene, 0.1, &Input::default());
    let logs = rt.take_logs();
    let warnings = logs.iter().filter(|l| l.level == Level::Warning).count();
    let printed: Vec<&str> = logs
        .iter()
        .filter(|l| l.level == Level::Info)
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(warnings, 8, "each once: {logs:?}");
    assert_eq!(
        printed,
        ["1  0.02", "0, 0, 0  1, 1, 1", "1  0.02", "0, 0, 0  1, 1, 1"]
    );
    let t = scene.transform(e);
    assert!(t.position.is_finite() && t.rotation.is_finite() && t.scale.is_finite());
    assert_eq!(rt.time_scale(), 1.0);
}

/// Each call into a script has the whole time budget: after one runs away (and is stopped)
/// the next still has its time, and so has a script read again later.
#[test]
fn every_call_has_the_whole_budget() {
    let dir = temp("budget");
    write(
        &dir,
        "spin.luau",
        "local S = GameScript()\nfunction S:update()\n    while true do\n    end\nend\nreturn S\n",
    );
    let work = "local W = GameScript()\nfunction W:update()\n    local x = 0\n    for i = 1, 200000 do\n        x += i\n    end\n    print(\"worked\")\nend\nreturn W\n";
    let work_path = write(&dir, "work.luau", work);
    let mut scene = Scene::new("t");
    with_script(&mut scene, "Spin", "spin");
    with_script(&mut scene, "Work", "work");
    let rt = Runtime::new(&scene, &source(&dir));
    let Ok(mut rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    rt.update(&mut scene, 0.1, &Input::default());
    let logs = rt.take_logs();
    let errors = logs.iter().filter(|l| l.level == Level::Error).count();
    assert_eq!(errors, 1, "only the runaway: {logs:?}");
    assert!(logs.iter().any(|l| l.text == "worked"), "{logs:?}");
    // Long after the last call, a script edited while playing is read again (its top
    // running a while).
    std::thread::sleep(crate::BUDGET + std::time::Duration::from_millis(100));
    write(
        &dir,
        "work.luau",
        &format!("local y = 0\nfor i = 1, 200000 do\n    y += i\nend\n{work}"),
    );
    let reloaded = rt.hot_reload();
    assert_eq!(reloaded, [work_path]);
    let errors: Vec<String> = rt
        .take_logs()
        .into_iter()
        .filter(|l| l.level == Level::Error)
        .map(|l| l.text)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The scripts of many entities get their instances once each, in hierarchy order, slot by
/// slot (found in one pass, not by searching every instance for each slot).
#[test]
fn instances_are_made_once_in_hierarchy_order() {
    let dir = temp("instances");
    write(&dir, "a.luau", "local A = GameScript()\nreturn A\n");
    write(&dir, "b.luau", "local B = GameScript()\nreturn B\n");
    let mut scene = Scene::new("t");
    let mut want: Vec<(EntityId, usize)> = Vec::new();
    for i in 0..3 {
        let p = scene.spawn(&format!("P{i}"), None);
        let c = scene.spawn(&format!("C{i}"), Some(p));
        for e in [p, c] {
            scene.insert(
                e,
                Scripts {
                    slots: vec![
                        ScriptSlot::new(ScriptRef::new("a")),
                        ScriptSlot::new(ScriptRef::default()),
                        ScriptSlot::new(ScriptRef::new("b")),
                    ],
                },
            );
            want.push((scene.id(e), 0));
            want.push((scene.id(e), 2));
        }
    }
    let rt = Runtime::new(&scene, &source(&dir));
    let Ok(mut rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    let got: Vec<(EntityId, usize)> = rt.instances.iter().map(|i| (i.entity, i.slot)).collect();
    assert_eq!(got, want);
    // Asked again for the same entities: nothing more.
    let all = scene.walk();
    rt.add_instances(&scene, all);
    assert_eq!(rt.instances.len(), want.len());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The engine's callbacks are found as `self.name` finds them, however the script has
/// them: its class's own, a base class's (through the class's metatable), one set on the
/// instance or on the class while playing; a field (not a function) by a callback's name isn't
/// called; scripts add_component made find theirs too.
#[test]
fn callbacks_are_found_wherever_the_script_has_them() {
    let (mut scene, _, mut rt) = probe(
        "callbacks",
        r#"local Base = {}
function Base:post_update()
    print("base post_update", self.entity.name)
end
local P = setmetatable(GameScript(), { __index = Base })
P.on_particle_system_stopped = 3
function P:start()
    print("start", self.entity.name)
    if self.entity.name == "Box" then
        self.update = function(me)
            print("own update")
            P.update = function() print("class update") end
            me.update = nil
        end
        Scene.spawn("Other"):add_component("Probe")
    end
end
return P
"#,
    );
    for _ in 0..3 {
        rt.update(&mut scene, 0.1, &Input::default());
    }
    assert_eq!(
        texts(&mut rt),
        [
            "start  Box",
            "own update",
            "base post_update  Box",
            "start  Other",
            "class update",
            "class update",
            "base post_update  Box",
            "base post_update  Other",
            "class update",
            "class update",
            "base post_update  Box",
            "base post_update  Other",
        ]
    );
}

/// How long the frames of many scripts take that have few of the lifecycle's functions
/// (`cargo test --release -p umbara_script --lib lifecycle_calls_are_measured -- --ignored
/// --nocapture`).
#[test]
#[ignore = "a measurement"]
fn lifecycle_calls_are_measured() {
    let dir = temp("lifecycle-bench");
    write(
        &dir,
        "few.luau",
        "local F = GameScript()\nF.n = 0\nfunction F:update(dt)\n    self.n += 1\nend\nreturn F\n",
    );
    let mut scene = Scene::new("t");
    for i in 0..3000 {
        with_script(&mut scene, &format!("E{i}"), "few");
    }
    let rt = Runtime::new(&scene, &source(&dir));
    let Ok(mut rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    let none = Input::default();
    rt.update(&mut scene, 0.016, &none);
    let started = std::time::Instant::now();
    for _ in 0..200 {
        rt.update(&mut scene, 0.016, &none);
    }
    println!("{:?} a frame", started.elapsed() / 200);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A visual script runs as its Luau; edited while playing, it's read again (compiled again);
/// broken, it says so and the game goes on with what it had.
#[test]
fn visual_scripts_run_and_reload() {
    let dir = temp("visual");
    let graph = |word: &str| {
        let src = format!(
            "local V = GameScript()\nfunction V:update(dt: number)\n    print(\"{word}\")\nend\nreturn V\n"
        );
        match crate::visual::convert::convert(&src).and_then(|c| c.graph.to_ron()) {
            Ok(t) => t,
            Err(e) => unreachable!("{e}"),
        }
    };
    let path = write(&dir, "v.uscriptgraph", &graph("one"));
    let mut scene = Scene::new("t");
    with_script(&mut scene, "Visual", "v");
    let d = dir.clone();
    let source = move |guid: &str| ScriptCode::read(&d.join(format!("{guid}.uscriptgraph")), &d);
    let rt = Runtime::new(&scene, &source);
    let Ok(mut rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    rt.update(&mut scene, 0.1, &Input::default());
    assert_eq!(texts(&mut rt), ["one"]);
    std::thread::sleep(std::time::Duration::from_millis(30));
    write(&dir, "v.uscriptgraph", &graph("two"));
    assert_eq!(rt.hot_reload(), std::slice::from_ref(&path));
    rt.update(&mut scene, 0.1, &Input::default());
    assert_eq!(texts(&mut rt), ["two"]);
    std::thread::sleep(std::time::Duration::from_millis(30));
    write(&dir, "v.uscriptgraph", "(nodes: [ broken");
    assert!(rt.hot_reload().is_empty());
    let logs = rt.take_logs();
    assert!(
        logs.iter()
            .any(|l| l.level == Level::Error && l.text.contains("v.uscriptgraph")),
        "{logs:?}"
    );
    rt.update(&mut scene, 0.1, &Input::default());
    assert_eq!(texts(&mut rt), ["two"], "goes on as it was");
    // A mistake while it runs names the file and a line of its Luau (the editor shows the
    // node that made it).
    std::thread::sleep(std::time::Duration::from_millis(30));
    let broken = graph("three")
        .replace("call:print", "callany")
        .replace("\"arg1\":", "\"name\": \"error\", \"arg1\":");
    write(&dir, "v.uscriptgraph", &broken);
    assert_eq!(rt.hot_reload(), std::slice::from_ref(&path));
    rt.update(&mut scene, 0.1, &Input::default());
    let logs = rt.take_logs();
    let Some(e) = logs.iter().find(|l| l.level == Level::Error) else {
        unreachable!("{logs:?}")
    };
    let line: String = e
        .text
        .split_once("v.uscriptgraph:")
        .map(|(_, r)| r.chars().take_while(char::is_ascii_digit).collect())
        .unwrap_or_default();
    let Ok(line) = line.parse::<usize>() else {
        unreachable!("{}", e.text)
    };
    let Ok(g) = crate::visual::ScriptGraph::from_ron(&broken) else {
        unreachable!()
    };
    let Ok(c) = g.compile("v") else {
        unreachable!()
    };
    let node = c.lines.get(line - 1).and_then(|id| g.node(*id));
    assert_eq!(node.map(|n| n.kind.as_str()), Some("callany"), "{}", e.text);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A piece of Luau run in the game as it is: an expression's value, statements' return, the
/// scene's functions and the scripts' state there, what it logs logged; a mistake is its error,
/// and the game goes on.
#[test]
fn snippets_run_in_the_game_as_it_is() {
    let (mut scene, e, mut rt) = probe(
        "eval",
        r#"local P = GameScript()
function P:update()
    self.n = (self.n or 0) + 1
end
return P
"#,
    );
    for _ in 0..3 {
        rt.update(&mut scene, 0.1, &Input::default());
    }
    assert_eq!(rt.eval(&mut scene, "1 + 2"), Ok("3".to_owned()));
    assert_eq!(
        rt.eval(&mut scene, "Scene.find(\"Box\").name"),
        Ok("\"Box\"".to_owned())
    );
    assert_eq!(
        rt.eval(&mut scene, "local b = Scene.find(\"Box\")\nb.transform.position = vector.create(1, 2, 3)\nprint(\"moved\")"),
        Ok("nil".to_owned())
    );
    assert_eq!(scene.transform(e).position, glam::Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(texts(&mut rt), ["moved"]);
    assert_eq!(
        rt.eval(&mut scene, "{1, 2, x = true}, nil"),
        Ok("{1, 2, x = true}, nil".to_owned())
    );
    let wrong = rt.eval(&mut scene, "error(\"nope\")");
    assert!(
        wrong.as_ref().is_err_and(|e| e.contains("nope")),
        "{wrong:?}"
    );
    assert!(rt.eval(&mut scene, "local = ").is_err());
    rt.update(&mut scene, 0.1, &Input::default());
    assert!(texts(&mut rt).is_empty());
}

/// The engine's functions are made once, with the state, and kept from frame to frame;
/// between frames they answer with an error rather than reach a frame that's over.
#[test]
fn engine_functions_are_kept_and_need_a_frame() {
    let (mut scene, e, mut rt) = probe("engine-kept", "return GameScript()\n");
    let get = |rt: &Runtime| rt.engine.get::<mlua::Function>("get");
    let Ok(first) = get(&rt) else {
        unreachable!("no engine.get");
    };
    for _ in 0..3 {
        rt.update(&mut scene, 0.1, &Input::default());
    }
    let Ok(now) = get(&rt) else {
        unreachable!("no engine.get");
    };
    assert!(first == now, "made again");
    let id = scene.id(e).0 as f64;
    let outside = first.call::<mlua::Value>((id, "position"));
    assert!(
        outside
            .as_ref()
            .is_err_and(|e| e.to_string().contains("only there while it runs")),
        "{outside:?}"
    );
    // In a frame (a snippet run in the game) it works.
    let mut t = scene.transform(e);
    t.position = glam::Vec3::new(1.0, 2.0, 3.0);
    scene.set_transform(e, t);
    assert_eq!(
        rt.eval(&mut scene, "Scene.find(\"Box\").transform.position.y"),
        Ok("2".to_owned())
    );
}

/// An entity's component handles are made the first time they're read, one per entity for
/// every reader, and forgotten with the entity; a script's own value by a handle's name wins.
#[test]
fn component_handles_are_made_when_read_and_kept() {
    let (mut scene, e, mut rt) = probe("handles-kept", "return GameScript()\n");
    rt.update(&mut scene, 0.1, &Input::default());
    let id = scene.id(e).0 as f64;
    let (Ok(entity_ref), Ok(instance), Ok(forget), Ok(class), Ok(fields)) = (
        rt.api.get::<mlua::Function>("entity_ref"),
        rt.api.get::<mlua::Function>("instance"),
        rt.api.get::<mlua::Function>("forget"),
        rt.lua.create_table(),
        rt.lua.create_table(),
    ) else {
        unreachable!("the prelude's functions");
    };
    let _ = class.set("spline", 5);
    let Ok(inst) = instance.call::<mlua::Table>((&class, id, fields, 0, mlua::Value::Nil)) else {
        unreachable!("no instance");
    };
    let handle = |t: &mlua::Table, k: &str| t.get::<mlua::Table>(k).map(|h| h.to_pointer());
    let Ok(entity) = entity_ref.call::<mlua::Table>(id) else {
        unreachable!("no entity handle");
    };
    assert!(
        inst.raw_get::<mlua::Value>("rigidbody")
            .is_ok_and(|v| v.is_nil()),
        "made before it was read"
    );
    let (Ok(mine), Ok(again), Ok(other)) = (
        handle(&inst, "rigidbody"),
        handle(&inst, "rigidbody"),
        handle(&entity, "rigidbody"),
    ) else {
        unreachable!("no rigid body handle");
    };
    assert_eq!(mine, again);
    assert_eq!(mine, other, "one per entity");
    assert!(
        inst.get::<f64>("spline").is_ok_and(|v| v == 5.0),
        "the script's own value"
    );
    // Held (a weakly kept handle nothing holds may be collected and made again).
    let Ok(before) = entity.get::<mlua::Table>("transform") else {
        unreachable!("no transform handle");
    };
    assert_eq!(handle(&entity, "transform").ok(), Some(before.to_pointer()));
    // Its entity gone, the next one with its id (the same scene loaded again) gets its own.
    let _ = forget.call::<()>(id);
    assert!(handle(&entity, "transform").is_ok_and(|h| h != before.to_pointer()));
}

/// The best of five runs of `n` calls of `run`: the time of one call. Timings are noisy on a
/// busy machine; the best run is the one least disturbed.
fn best_of(n: u32, mut run: impl FnMut()) -> std::time::Duration {
    (0..5)
        .map(|_| {
            let start = std::time::Instant::now();
            for _ in 0..n {
                run();
            }
            start.elapsed() / n
        })
        .min()
        .unwrap_or_default()
}

/// What a frame of a scene with one small script costs the host (a timing, run by hand in
/// release: `cargo test --release -p umbara_script frame_cost -- --ignored --nocapture`).
#[test]
#[ignore = "a timing, run by hand"]
fn frame_cost() {
    let (mut scene, _, mut rt) = probe(
        "frame-cost",
        r#"local P = GameScript()
function P:update()
    self.n = (self.n or 0) + 1
end
return P
"#,
    );
    let input = Input::default();
    let each = best_of(5000, || rt.update(&mut scene, 1.0 / 60.0, &input));
    println!("a frame: {each:?}");
}

/// What scripts' component handles cost: an instance made (its time, and what it keeps) and
/// another entity's transform read (a timing, run by hand in release:
/// `cargo test --release -p umbara_script handle_cost -- --ignored --nocapture`).
#[test]
#[ignore = "a timing, run by hand"]
fn handle_cost() {
    let (mut scene, e, mut rt) = probe("handle-cost", "return GameScript()\n");
    rt.update(&mut scene, 0.1, &Input::default());
    let id = scene.id(e).0 as f64;
    let (Ok(instance), Ok(class)) = (
        rt.api.get::<mlua::Function>("instance"),
        rt.lua.create_table(),
    ) else {
        unreachable!("no api.instance");
    };
    let n = 10_000;
    let _ = rt.lua.gc_collect();
    let before = rt.lua.used_memory();
    let start = std::time::Instant::now();
    let made: Vec<mlua::Table> = (0..n)
        .filter_map(|_| {
            let fields = rt.lua.create_table().ok()?;
            instance
                .call::<mlua::Table>((&class, id, fields, 0, mlua::Value::Nil))
                .ok()
        })
        .collect();
    let each = start.elapsed() / n;
    let _ = rt.lua.gc_collect();
    let bytes = rt.lua.used_memory().saturating_sub(before) / n as usize;
    println!("an instance: {each:?}, {bytes} bytes kept");
    assert_eq!(made.len(), n as usize);

    let reads = 200_000;
    let code = format!(
        "local b = Scene.find(\"Box\")\nfor i = 1, {reads} do\n    local p = b.transform.position\nend"
    );
    let each = best_of(1, || {
        let _ = rt.eval(&mut scene, &code);
    }) / reads;
    println!("other.transform.position: {each:?}");
}
