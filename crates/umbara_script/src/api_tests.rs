//! The parts of the script API no other test ran (`api_untested.txt` lists what's left): each
//! run the way a game uses it, and what it did checked.

use std::path::{Path, PathBuf};

use glam::Vec3;
use umbara_scene::components::{ScriptRef, ScriptSlot, Scripts, Transform};
use umbara_scene::{Entity, Scene};

use crate::{GraphicsSettings, Input, Level, Runtime, ScriptCode, UiArg};

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("umbara-api-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    let _ = std::fs::write(&p, text);
    p
}

/// The probe's one script, and its folder as the project's Assets (what scripts save goes
/// there).
struct ProbeSource {
    path: PathBuf,
    dir: PathBuf,
}

impl crate::ScriptSource for ProbeSource {
    fn script(&self, _: &str) -> Result<ScriptCode, String> {
        ScriptCode::read(&self.path, &self.dir)
    }

    fn assets_folder(&self) -> Option<PathBuf> {
        Some(self.dir.join("Assets"))
    }
}

/// A scene with an entity "Box" running `code`, made ready by `setup` first.
pub(crate) struct Probe {
    pub(crate) scene: Scene,
    pub(crate) e: Entity,
    pub(crate) rt: Runtime,
}

impl Probe {
    pub(crate) fn new(tag: &str, code: &str, setup: impl FnOnce(&mut Scene, Entity)) -> Probe {
        let dir = temp(tag);
        let path = write(&dir, "Probe.luau", code);
        let mut scene = Scene::new("t");
        let e = scene.spawn("Box", None);
        setup(&mut scene, e);
        scene.insert(
            e,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new("probe"))],
            },
        );
        let source = ProbeSource { path, dir };
        let rt = Runtime::new(&scene, &source);
        let Ok(rt) = rt else {
            unreachable!("{:?}", rt.err());
        };
        Probe { scene, e, rt }
    }

    /// A frame of `dt` with `input`: what scripts logged (warnings and errors marked so).
    pub(crate) fn frame(&mut self, dt: f32, input: &Input) -> Vec<String> {
        self.rt.update(&mut self.scene, dt, input);
        self.logs()
    }

    fn logs(&mut self) -> Vec<String> {
        self.rt
            .take_logs()
            .into_iter()
            .map(|l| match l.level {
                Level::Warning => format!("warn: {}", l.text),
                Level::Error => format!("error: {}", l.text),
                _ => l.text,
            })
            .collect()
    }
}

/// The properties `declare <table>: {` has, with their types.
fn table_properties(table: &str) -> Vec<(String, String)> {
    let head = format!("declare {table}: {{\n");
    let defs = crate::DEFINITIONS;
    let Some(start) = defs.find(&head) else {
        return Vec::new();
    };
    defs[start + head.len()..]
        .lines()
        .take_while(|l| *l != "}")
        .filter_map(|l| l.strip_prefix('\t'))
        .filter(|l| !l.starts_with("--") && !l.starts_with('['))
        .filter_map(|l| {
            let (k, t) = l.split_once(':')?;
            let t = t.trim().trim_end_matches(',');
            (!t.contains("->")).then(|| (k.trim().to_owned(), t.to_owned()))
        })
        .collect()
}

/// The settings of `table` the test below changes: those of a value's type (not an asset).
pub(crate) fn generated_settings(table: &str) -> Vec<String> {
    table_properties(table)
        .into_iter()
        .filter(|(_, t)| {
            matches!(t.as_str(), "number" | "boolean" | "vector") || t.starts_with('"')
        })
        .map(|(k, _)| k)
        .collect()
}

/// What scripts read but can't set (`Graphics.hdr_supported`, the host's).
const READ_ONLY: [&str; 1] = ["hdr_supported"];

/// Every setting `Lighting` and `Graphics` declare takes a new value and reads it back
/// changed (one a later version adds is checked as well); those only read refuse one.
#[test]
fn every_declared_lighting_and_graphics_setting_changes() {
    for table in ["Lighting", "Graphics"] {
        let mut lines = Vec::new();
        for (name, ty) in table_properties(table) {
            let new = match ty.as_str() {
                "number" => "if before >= 1 then before - 1 elseif before > 0.5 then before - 0.25 else before + 0.25".to_owned(),
                "boolean" => "not before".to_owned(),
                "vector" => "before * 0.5 + vector.create(0.1, 0.2, 0.3)".to_owned(),
                t if t.starts_with('"') => {
                    let options: Vec<&str> = t.split('|').map(str::trim).collect();
                    format!("(function() for _, o in {{ {} }} do if o ~= before then return o end end return before end)()", options.join(", "))
                }
                // Assets (an HDRI): not a value to make up.
                _ => continue,
            };
            if READ_ONLY.contains(&name.as_str()) {
                lines.push(format!(
                    "    do\n        local before = {table}.{name}\n        print(\"{name}\", not pcall(function() ({table} :: any).{name} = {new} end))\n    end"
                ));
                continue;
            }
            lines.push(format!(
                "    do\n        local before = {table}.{name}\n        {table}.{name} = {new}\n        print(\"{name}\", {table}.{name} ~= before)\n    end"
            ));
        }
        assert!(lines.len() > 10, "{table}'s settings");
        let code = format!(
            "local P = {{}}\nfunction P:start()\n{}\nend\nreturn P\n",
            lines.join("\n")
        );
        let mut p = Probe::new("settings", &code, |_, _| {});
        p.rt.set_graphics(&GraphicsSettings::default());
        let logs = p.frame(0.1, &Input::default());
        let unchanged: Vec<&String> = logs.iter().filter(|l| !l.ends_with("true")).collect();
        assert!(
            unchanged.is_empty(),
            "{table}: {unchanged:?} (all: {logs:?})"
        );
        assert_eq!(logs.len(), lines.len(), "{logs:?}");
    }
}

/// A colour made at run time (`Color(...)`, a field's declaration too) works as the vector
/// it holds: sums, scales, mixes, its parts by x/y/z or r/g/b, compared with another colour,
/// printed. (Compared with a vector it's never equal: Luau compares a table and a vector as
/// different things.)
#[test]
fn colours_made_at_run_time_are_vectors_to_maths() {
    let mut p = Probe::new(
        "colours",
        r#"local P = {}
function P:start()
    local white, sky = Color(1, 1, 1), Color(0.6, 0.9, 1)
    local mid = white + (sky - white) * 0.5
    print(string.format("%.2f %.2f %.2f", mid.x, mid.y, mid.z))
    print(typeof(mid), (white * 0.5).y, (-white).x, (sky / 2).x, Color(0.25, 0.5, 0.75).g)
    print(Color(1, 0, 0) == Color(1, 0, 0), Color(1, 0, 0) == Color(0, 1, 0), tostring(Color(1, 0.5, 0)))
    print(vector.create(1, 1, 1) - Color(0, 1, 1), 2 * Color(1, 0, 0))
end
return P"#,
        |_, _| {},
    );
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        [
            "0.80 0.95 1.00",
            "vector  0.5  -1  0.30000001192092896  0.5",
            "true  false  Color(1, 0.5, 0)",
            "1, 0, 0  2, 0, 0",
        ],
        "{logs:?}"
    );
}

/// Keys let go, the mouse, gamepads and players, maps turned off and on, rebinding cancelled
/// and bindings reset.
#[test]
fn input_reads_the_mouse_pads_players_and_maps() {
    let mut p = Probe::new(
        "input",
        r#"local P = {}
function P:start()
    print(Input.disable_map("Gameplay"), Input.map_enabled("Gameplay"), Input.enable_map("Gameplay"), Input.map_enabled("Gameplay"))
    Input.rebind("Jump", 1, "<Keyboard>/j")
    print(Input.binding("Jump"))
    Input.reset_bindings("Jump")
    print(Input.binding("Jump"))
    print(Input.start_rebind("Jump", 1), Input.rebinding())
    Input.cancel_rebind()
    print(Input.rebinding())
end
function P:update(dt)
    local x, y = Input.mouse_position()
    local dx, dy = Input.mouse_delta()
    print(Input.key_released("q"), Input.mouse_button(0), Input.mouse_button(1), x, y, dx, dy, Input.mouse_wheel())
    print(Input.gamepad_connected(1), Input.gamepad_button("south"), Input.gamepad_button_pressed("south"), math.floor(Input.gamepad_axis("left_x") * 100 + 0.5) / 100)
    print(Input.players(), Input.player(1).held("Jump"), Input.released("Jump"))
end
function P:post_update(dt)
    if Input.released("Jump") then print("let go") end
end
return P
"#,
        |_, _| {},
    );
    let start = p.frame(0.1, &Input::default());
    assert_eq!(start[0], "true  false  true  true", "{start:?}");
    assert_eq!(start[1], "<Keyboard>/j");
    assert_eq!(start[2], "<Keyboard>/space", "back to the default");
    assert_eq!(start[3], "true  true");
    assert_eq!(start[4], "false");
    let mut input = Input::default();
    input.released.insert("q".into());
    input.released.insert("space".into());
    input.buttons = [true, false, false];
    input.mouse = [120.0, 40.0];
    input.mouse_delta = [3.0, -2.0];
    input.wheel = 1.0;
    let mut pad = crate::GamepadState {
        connected: true,
        ..Default::default()
    };
    pad.down.insert("south".into());
    pad.pressed.insert("south".into());
    // Past the stick's dead zone (0.15), stretched: 0.575 reads as a half.
    pad.axes.insert("left_x".into(), 0.575);
    input.gamepads.push(pad);
    let logs = p.frame(0.1, &input);
    assert_eq!(
        &logs[logs.len() - 3..],
        [
            "true  true  false  120  40  3  -2  1",
            "true  true  true  0.5",
            // Jump held on the pad: not let go yet.
            "1  true  false"
        ],
        "{logs:?}"
    );
    let mut up = Input::default();
    up.gamepads.push(crate::GamepadState {
        connected: true,
        released: ["south".to_owned()].into_iter().collect(),
        ..Default::default()
    });
    let logs = p.frame(0.1, &up);
    assert_eq!(logs.last().map(String::as_str), Some("let go"), "{logs:?}");
}

/// Rotations from parts or between directions, planes through points, boxes round points,
/// angles eased and rotations' own sums.
#[test]
fn maths_types_build_and_measure() {
    let mut p = Probe::new(
        "maths",
        r#"local P = {}
local function f(x: number) return string.format("%.2f", x) end
local function n(x: number) return if math.abs(x) < 0.005 then 0 else x end
local function v(x: vector) return string.format("%.2f %.2f %.2f", n(x.x), n(x.y), n(x.z)) end
function P:start()
    local q = Quat.new(0, 0, 0, 2):normalized()
    print(f(q.w), f(q:dot(Quat.identity)))
    local turn = Quat.from_to(vector.create(1, 0, 0), vector.create(0, 1, 0))
    print(v(turn * vector.create(1, 0, 0)), f(turn:angle_to(Quat.identity)))
    local deg, axis = turn:to_angle_axis()
    print(f(deg), v(axis))
    local plane = Plane.from_points(vector.zero, vector.create(1, 0, 0), vector.create(0, 0, 1))
    print(v(plane.normal), f(plane:distance_to(vector.create(0, -3, 0))), v(plane:flipped().normal))
    local b = Bounds.around({ vector.create(1, 2, 3), vector.create(-1, 0, 5) }) :: Bounds
    print(v(b.center), v(b.size), f(b:distance(vector.create(4, 1, 4))), v(b:expand(2).size))
    print(Bounds.around({}))
    print(v(Maths.slerp(vector.create(1, 0, 0), vector.create(0, 0, 1), 0.5)))
    local a, speed = Maths.smooth_damp_angle(350, 10, 0, 0.1, nil, 0.1)
    print(a > 350 or a < 10, speed > 0)
end
return P
"#,
        |_, _| {},
    );
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        [
            "1.00  1.00",
            "0.00 1.00 0.00  90.00",
            "90.00  0.00 0.00 1.00",
            "0.00 -1.00 0.00  3.00  0.00 1.00 0.00",
            // Expanded by 2 in all: 1 each side.
            "0.00 1.00 4.00  2.00 2.00 2.00  3.00  4.00 4.00 4.00",
            "nil",
            "0.71 0.00 0.71",
            "true  true",
        ]
    );
}

/// Many rays at once (enough to be shared out over the worker threads) answer just as each
/// cast alone does, misses as `false`, in order; lists of different lengths are an error.
/// An entity's handle is the same one whichever query gives it.
#[test]
fn raycast_batches_answer_as_single_rays_do() {
    use umbara_scene::components::Collider;
    let mut p = Probe::new(
        "batch",
        r#"local P = {}
local done = false
function P:physics_update(dt)
    if done then
        return
    end
    done = true
    local origins, directions = {}, {}
    for i = 1, 200 do
        local y = (i % 20) * 0.1 - 1
        local z = (i // 20) * 0.2 - 1
        origins[i] = vector.create(-10, y, z)
        directions[i] = vector.create(1, (i % 3) * 0.01, 0)
    end
    local hits = Physics.raycast_batch(origins, directions, 30)
    local same, hit, missed = #hits == 200, 0, 0
    for i, h in hits do
        local one = Physics.raycast(origins[i], directions[i], 30)
        if h then
            hit += 1
            same = same and one ~= nil and one.entity == h.entity
                and vector.magnitude(one.point - h.point) < 1e-5 and one.distance == h.distance
        else
            missed += 1
            same = same and h == false and one == nil
        end
    end
    print(same, hit, missed)
    print(#Physics.raycast_batch({}, {}))
    local ok, err = pcall(Physics.raycast_batch, origins, { vector.create(1, 0, 0) })
    print(ok, string.find(tostring(err), "200 origins but 1 directions", 1, true) ~= nil)
    -- One handle an entity, whoever asks.
    local wall = Scene.find("Wall A") :: Entity
    local first = Physics.raycast(vector.create(-10, 0, 0), vector.create(1, 0, 0), 30)
    print(rawequal(wall, Scene.find("Wall A")), first ~= nil and rawequal(first.entity, wall))
end
return P
"#,
        |scene, _| {
            for (name, x) in [("Wall A", 5.0), ("Wall B", 8.0)] {
                let w = scene.spawn(name, None);
                scene.set_transform(w, Transform::from_position(Vec3::new(x, 0.0, 0.0)));
                scene.insert(w, Collider::default());
            }
        },
    );
    let mut logs = Vec::new();
    for _ in 0..3 {
        logs.extend(p.frame(1.0 / 50.0, &Input::default()));
    }
    let [all, empty, mismatched, handles] = &logs[..] else {
        unreachable!("four lines: {logs:?}");
    };
    assert_eq!(handles, "true  true");
    let parts: Vec<&str> = all.split("  ").collect();
    assert_eq!(parts[0], "true", "{logs:?}");
    let (hit, missed): (u32, u32) = (parts[1].parse().unwrap_or(0), parts[2].parse().unwrap_or(0));
    assert_eq!(hit + missed, 200);
    assert!(hit > 20 && missed > 20, "some of each: {logs:?}");
    assert_eq!(empty, "0");
    assert_eq!(mismatched, "false  true");
}

/// Gravity changed, bodies pushed at a point and turned, moved and turned by script, put to
/// sleep and woken; every hit along a ray, a sphere swept, the bodies in a box.
#[test]
fn physics_bodies_and_queries() {
    use umbara_scene::components::{Collider, RigidBody};
    let mut p = Probe::new(
        "physics",
        r#"local P = {}
local function f(x: number) return string.format("%.2f", x) end
function P:start()
    Physics.gravity = vector.create(0, -1, 0)
    print(Physics.gravity.y)
end
function P:physics_update(dt)
    if Time.frame ~= 2 then
        return
    end
    local ball = Scene.find("Ball") :: Entity
    local body = ball.rigidbody
    body:add_force_at(vector.create(0, 0, 10), ball.transform.world_position + vector.create(0, 1, 0), "impulse")
    body:add_torque(vector.create(0, 5, 0), "impulse")
    print(f(body.velocity.z), body.angular_velocity.y > 0, math.abs(body.angular_velocity.x) > 0)
    body:sleep()
    print(body.is_sleeping)
    body:wake_up()
    print(body.is_sleeping)
    local hits = Physics.raycast_all(vector.create(-10, 0, 0), vector.create(1, 0, 0), 30)
    print(#hits, hits[1] and hits[1].entity.name)
    local hit = Physics.spherecast(vector.create(-10, 0, 0), 0.5, vector.create(1, 0, 0), 30)
    print(hit and hit.entity.name, hit and f(hit.distance))
    print(#Physics.overlap_box(vector.create(5, 0, 0), vector.create(1, 1, 1)))
    local kin = Scene.find("Lift") :: Entity
    kin.rigidbody:move_position(vector.create(0, 3, 0))
    kin.rigidbody:move_rotation(vector.create(0, 90, 0))
end
return P
"#,
        |scene, _| {
            let ball = scene.spawn("Ball", None);
            scene.insert(ball, RigidBody::default());
            scene.insert(ball, Collider::default());
            for (name, x) in [("Wall A", 5.0), ("Wall B", 8.0)] {
                let w = scene.spawn(name, None);
                scene.set_transform(w, Transform::from_position(Vec3::new(x, 0.0, 0.0)));
                scene.insert(w, Collider::default());
            }
            let lift = scene.spawn("Lift", None);
            scene.set_transform(lift, Transform::from_position(Vec3::new(0.0, -5.0, 0.0)));
            scene.insert(
                lift,
                RigidBody {
                    body_type: umbara_scene::components::BodyType::Kinematic,
                    ..Default::default()
                },
            );
            scene.insert(lift, Collider::default());
        },
    );
    let mut logs = Vec::new();
    for _ in 0..4 {
        logs.extend(p.frame(1.0 / 50.0, &Input::default()));
    }
    assert_eq!(logs[0], "-1");
    assert_eq!(
        logs[1], "10.00  true  true",
        "pushed above its centre: it turns over too"
    );
    assert_eq!(logs[2..4], ["true", "false"]);
    assert_eq!(logs[4], "3  Ball", "{logs:?}");
    // The sphere (0.5) meets the ball's box (half 0.5) 1 short of its centre.
    assert_eq!(logs[5], "Ball  9.00");
    assert_eq!(logs[6], "1");
    let Some(lift) = p.scene.find("Lift") else {
        unreachable!("the lift");
    };
    let at = p.scene.global_matrix(lift).w_axis;
    assert!((at.y - 3.0).abs() < 1e-3, "moved: {at}");
}

/// Saves deleted by key, cleared, written now; slots listed and deleted.
#[test]
fn save_slots_are_written_listed_and_deleted() {
    let dir = temp("slots");
    let saves = dir.join("Saves");
    let mut p = Probe::new(
        "slots",
        r#"local P = {}
function P:start()
    Save.set("a", 1)
    Save.set("b", 2)
    print(Save.delete("a"), Save.delete("a"), table.concat(Save.keys(), ","))
    Save.write()
    Save.slot = "second"
    Save.set("c", 3)
    Save.write()
    local slots = Save.slots()
    table.sort(slots)
    print(table.concat(slots, ","))
    Save.clear()
    print(#Save.keys())
    Save.delete_slot("save")
    print(table.concat(Save.slots(), ","))
end
return P
"#,
        |_, _| {},
    );
    p.rt.set_saves(crate::save::Saves::at(&saves));
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(logs, ["true  false  b", "save,second", "0", "second"]);
    assert!(!saves.join("save.usave").exists(), "deleted");
    assert!(saves.join("second.usave").exists(), "written by Save.write");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The clock's other names and its unscaled time; warnings and errors logged at their level.
#[test]
fn time_and_log_levels() {
    let mut p = Probe::new(
        "time",
        r#"local P = {}
function P:update(dt)
    Time.time_scale = 0.5
    print(Time.dt == dt, Time.delta == dt, Time.fixed_dt > 0, Time.unscaled_time >= Time.time)
    Log.warn("careful")
    Log.error("broken")
end
return P
"#,
        |_, _| {},
    );
    p.frame(0.1, &Input::default());
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        ["true  true  true  true", "warn: careful", "error: broken"]
    );
}

/// Every material's colours and textures set and cleared; a renderer's own whole numbers and
/// vectors.
#[test]
fn shader_globals_and_renderer_properties() {
    use umbara_scene::components::MeshRenderer;
    let mut p = Probe::new(
        "shader",
        r#"local P = {}
function P:start()
    Shader.set_global_color("tint", vector.create(1, 0, 0), 0.5)
    Shader.set_global_texture("noise", "path:Textures/Noise.png")
    print(Shader.get_global("tint"))
    print(Shader.get_global("noise"))
    Shader.clear_global("tint")
    print(Shader.get_global("tint"))
    Shader.clear_global()
    print(Shader.get_global("noise"))
    self.renderer:set_int("steps", 3)
    self.renderer:set_vector("wind", vector.create(1, 2, 3), 4)
    print(self.renderer:get_property("steps"))
    print(self.renderer:get_property("wind"))
end
return P
"#,
        |scene, e| scene.insert(e, MeshRenderer::default()),
    );
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        [
            "1, 0, 0  0.5",
            "path:Textures/Noise.png",
            "",
            "",
            "3",
            "1, 2, 3  4"
        ]
    );
}

/// An animator's parameters of every kind read back; triggers set and reset; a layer's weight.
#[test]
fn animator_parameters_triggers_and_layers() {
    use umbara_scene::animator::{
        AnimatorController, AnimatorLayer, Parameter, ParameterKind, State,
    };
    use umbara_scene::components::{Animator, AnimatorRef};
    let mut p = Probe::new(
        "animator",
        r#"local P = {}
function P:update(dt)
    if Time.frame ~= 2 then
        return
    end
    local a = self.animator
    a:set_float("speed", 2.5)
    a:set_integer("lives", 3)
    a:set_bool("armed", true)
    a:set_trigger("jump")
    print(a:get_float("speed"), a:get_integer("lives"), a:get_bool("armed"), a:get_bool("jump"))
    a:reset_trigger("jump")
    print(a:get_bool("jump"))
    a:set_layer_weight("Upper", 0.25)
    print(a:get_layer_weight(1))
    a:set_layer_weight(1, 0.5)
    print(a:get_layer_weight("Upper"))
end
return P
"#,
        |scene, e| {
            scene.insert(
                e,
                Animator {
                    controller: AnimatorRef::new("ctl"),
                    ..Default::default()
                },
            );
        },
    );
    p.frame(0.1, &Input::default());
    let param = |name: &str, kind| Parameter {
        name: name.into(),
        kind,
        default: 0.0,
    };
    p.rt.provide_animator(
        "ctl",
        AnimatorController {
            parameters: vec![
                param("speed", ParameterKind::Float),
                param("lives", ParameterKind::Int),
                param("armed", ParameterKind::Bool),
                param("jump", ParameterKind::Trigger),
            ],
            states: vec![State {
                name: "Idle".into(),
                ..Default::default()
            }],
            default_state: "Idle".into(),
            layers: vec![AnimatorLayer {
                name: "Upper".into(),
                weight: 1.0,
                mask: Vec::new(),
                states: vec![State {
                    name: "Aim".into(),
                    ..Default::default()
                }],
                default_state: "Aim".into(),
                transitions: Vec::new(),
                entry_position: None,
                any_state_position: None,
            }],
            ..Default::default()
        },
    );
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(logs, ["2.5  3  true  true", "false", "0.25", "0.5"]);
    let id = p.scene.id(p.e);
    let state = p.rt.animator_state(id).unwrap_or_default();
    assert!(state.contains("lives=3"), "{state}");
}

/// Entities cloned and destroyed through `Scene`, a component taken off, a transform turned to
/// look at a point and directions brought back into its space; coroutines stopped.
#[test]
fn scenes_entities_and_coroutines() {
    use umbara_scene::components::Light;
    let mut p = Probe::new(
        "entities",
        r#"local P = {}
local function n(x: number) return if math.abs(x) < 0.005 then 0 else x end
local function v(x: vector) return string.format("%.2f %.2f %.2f", n(x.x), n(x.y), n(x.z)) end
function P:start()
    local twin = Scene.clone(self.entity) :: Entity
    print(twin.name, twin ~= self.entity)
    Scene.destroy(twin)
    self.entity:remove_component("Light")
    print(self.entity:get_component("Light"))
    self.transform:look_at(self.transform.position + vector.create(1, 0, 0))
    print(v(self.transform.forward))
    print(v(self.transform:inverse_transform_direction(vector.create(1, 0, 0))))
    print(v(self.transform:inverse_transform_vector(vector.create(1, 0, 0))))
    local ticking = self:start_coroutine(function()
        while true do
            print("tick")
            wait_frames(1)
        end
    end)
    self:start_coroutine(function()
        wait_frames(1)
        print("never")
    end)
    self._ticking = ticking
end
function P:update(dt)
    if Time.frame == 2 then
        self:stop_coroutine(self._ticking)
        self:stop_all_coroutines()
        print("stopped")
    end
end
return P
"#,
        |scene, e| {
            scene.set_transform(
                e,
                Transform {
                    scale: Vec3::splat(2.0),
                    ..Default::default()
                },
            );
            scene.insert(e, Light::default());
        },
    );
    let mut logs = Vec::new();
    for _ in 0..4 {
        logs.extend(p.frame(0.1, &Input::default()));
    }
    assert_eq!(
        logs,
        [
            "Box  true",
            "nil",
            "1.00 0.00 0.00",
            // Forward is the entity's -Z: the world's +X, seen from it.
            "0.00 0.00 -1.00",
            "0.00 0.00 -0.50",
            "tick",
            "stopped",
        ]
    );
    let boxes = p
        .scene
        .walk()
        .into_iter()
        .filter(|&e| p.scene.name(e) == "Box")
        .count();
    assert_eq!(boxes, 1, "the clone was destroyed");
}

/// What a UI element's scripts hear: clicks, the pointer coming and going, pressed and let
/// go, drags, a value changed, text submitted; collisions and triggers going on and ending.
#[test]
fn interface_and_contact_callbacks() {
    let mut p = Probe::new(
        "callbacks",
        r#"local P = {}
function P:on_click() print("click") end
function P:on_pointer_enter(e) print("enter", e.position.x) end
function P:on_pointer_exit(e) print("exit") end
function P:on_pointer_down(e) print("down") end
function P:on_pointer_up(e) print("up") end
function P:on_pointer_click(e) print("pointer click") end
function P:on_begin_drag(e) print("begin", e.delta.x) end
function P:on_end_drag(e) print("end") end
function P:on_value_changed(v) print("value", v) end
function P:on_submit(text) print("submit", text) end
return P
"#,
        |_, _| {},
    );
    p.frame(0.1, &Input::default());
    let id = p.scene.id(p.e);
    let at = UiArg::Pointer {
        x: 10.0,
        y: 20.0,
        dx: 3.0,
        dy: 0.0,
    };
    p.rt.click(id);
    for callback in [
        "on_pointer_enter",
        "on_pointer_down",
        "on_pointer_up",
        "on_pointer_click",
        "on_begin_drag",
        "on_end_drag",
        "on_pointer_exit",
    ] {
        p.rt.ui_event(id, callback, at.clone());
    }
    p.rt.ui_event(id, "on_value_changed", UiArg::Number(0.75));
    p.rt.ui_event(id, "on_submit", UiArg::Text("Ada".into()));
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        [
            "click",
            "enter  10",
            "down",
            "up",
            "pointer click",
            "begin  3",
            "end",
            "exit",
            "value  0.75",
            "submit  Ada"
        ]
    );
}

/// A body staying in contact and leaving it; one staying in a trigger and leaving it.
#[test]
fn collisions_and_triggers_stay_and_end() {
    use umbara_scene::components::{Collider, RigidBody};
    let mut p = Probe::new(
        "contacts",
        r#"local P = {}
local seen = {}
local function once(what: string, name: string)
    if not seen[what] then
        seen[what] = true
        print(what, name)
    end
end
function P:on_collision_stay(c) once("stay", c.entity.name) end
function P:on_collision_exit(c) once("exit", c.entity.name) end
function P:on_trigger_stay(other) once("in", other.name) end
function P:on_trigger_exit(other) once("out", other.name) end
function P:physics_update(dt)
    if Time.frame == 20 then
        self.entity.rigidbody.velocity = vector.create(0, 0, 0)
        self.transform.position = vector.create(0, 30, 0)
    end
end
return P
"#,
        |scene, e| {
            scene.set_transform(e, Transform::from_position(Vec3::new(0.0, 0.6, 0.0)));
            scene.insert(e, RigidBody::default());
            scene.insert(e, Collider::default());
            let floor = scene.spawn("Floor", None);
            scene.insert(
                floor,
                Collider {
                    size: Vec3::new(10.0, 0.2, 10.0),
                    ..Default::default()
                },
            );
            let zone = scene.spawn("Zone", None);
            scene.insert(
                zone,
                Collider {
                    is_trigger: true,
                    size: Vec3::splat(3.0),
                    ..Default::default()
                },
            );
        },
    );
    let mut logs = Vec::new();
    for _ in 0..30 {
        logs.extend(p.frame(1.0 / 50.0, &Input::default()));
    }
    logs.sort();
    assert_eq!(
        logs,
        ["exit  Floor", "in  Zone", "out  Zone", "stay  Floor"]
    );
}

/// Points round a circle; an empty element under a canvas.
#[test]
fn interface_builders() {
    let mut p = Probe::new(
        "builders",
        r#"local P = {}
function P:start()
    local ring = UI.circle(vector.create(10, 10, 0), 5, 4)
    print(#ring, ring[1].x, ring[1].y)
    local canvas = UI.canvas()
    local box = UI.element(canvas, { name = "Panel" })
    print(box.name, box.parent == canvas, box:get_component("UI Rect") ~= nil)
end
return P
"#,
        |_, _| {},
    );
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(logs[1], "Panel  true  true", "{logs:?}");
    assert!(
        logs[0].starts_with('4') || logs[0].starts_with('5'),
        "{logs:?}"
    );
}

/// The application's focus and pause, the screen's refresh rate, CSV text read.
#[test]
fn app_screen_and_data() {
    let mut p = Probe::new(
        "app",
        r#"local P = {}
function P:start()
    print(App.focused, App.paused, Screen.refresh_rate >= 0)
    local rows = Data.parse_csv("name,score\nAda,3\nBob,5\n", true)
    print(#rows, rows[2].name, rows[2].score)
    local raw = Data.parse_csv("a,b\n1,2\n")
    print(#raw, raw[2][2])
end
return P
"#,
        |_, _| {},
    );
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(logs, ["true  false  true", "2  Bob  5", "2  2"]);
}

/// Runs frames until `want` lines are logged (or a few seconds pass), sleeping a little
/// between them: what comes over the network comes on other threads.
#[cfg(not(target_arch = "wasm32"))]
fn until_logged(p: &mut Probe, want: usize) -> Vec<String> {
    let mut logs = Vec::new();
    let start = std::time::Instant::now();
    while logs.len() < want && start.elapsed() < std::time::Duration::from_secs(5) {
        logs.extend(p.frame(1.0 / 60.0, &Input::default()));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    logs
}

/// A script listens, connects to itself over TCP and echoes; asks with `Http.request`; talks
/// to a WebSocket server; and is told WebRTC peers are for browsers.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn scripts_listen_connect_request_and_open_websockets() {
    use std::io::{Read, Write};
    let Ok(http) = std::net::TcpListener::bind("127.0.0.1:0") else {
        unreachable!("a local port");
    };
    let Ok(ws) = std::net::TcpListener::bind("127.0.0.1:0") else {
        unreachable!("a local port");
    };
    let (http_port, ws_port) = (
        http.local_addr().map_or(0, |a| a.port()),
        ws.local_addr().map_or(0, |a| a.port()),
    );
    let asked = std::thread::spawn(move || {
        let Ok((mut s, _)) = http.accept() else {
            return Vec::new();
        };
        let got = crate::net::tests::read_request(&mut s);
        let _ = s.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
        got
    });
    std::thread::spawn(move || {
        let Ok((mut s, _)) = ws.accept() else {
            return;
        };
        let mut got = Vec::new();
        let mut buf = [0u8; 1024];
        while !got.windows(4).any(|w| w == b"\r\n\r\n") {
            match s.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        let _ = s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n");
        // Its first frame (masked, short): echoed back as text.
        let mut frame = Vec::new();
        while frame.len() < 2 || frame.len() < 6 + usize::from(frame[1] & 0x7f) {
            match s.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => frame.extend_from_slice(&buf[..n]),
            }
        }
        let len = usize::from(frame[1] & 0x7f);
        let mask = [frame[2], frame[3], frame[4], frame[5]];
        let text: Vec<u8> = frame[6..6 + len]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        let mut echo = vec![0x81, len as u8];
        echo.extend_from_slice(&text);
        let _ = s.write_all(&echo);
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
    let mut p = Probe::new(
        "online",
        &format!(
            r#"local P = {{}}
function P:start()
    self.server = Net.listen(0)
    self.server.on_connection = function(conn)
        conn.on_message = function(data)
            conn:send("echo " .. data)
        end
    end
    local r = Http.request({{ url = "http://127.0.0.1:{http_port}/scores", method = "PUT", body = "7" }})
    r.on_done = function(done) print("http", done.status) end
    self.ws = Net.websocket("ws://127.0.0.1:{ws_port}/live")
    self.ws.on_open = function(c) c:send_text("hello") end
    self.ws.on_message = function(data) print("ws", data) end
    local ok, err = pcall(Net.peer)
    print("peer", not ok and string.find(tostring(err), "browsers") ~= nil)
end
function P:update(dt)
    if self.server.open and not self.client then
        local port = tonumber(string.match(self.server.local_address :: string, ":(%d+)$")) :: number
        self.client = Net.tcp("127.0.0.1", port)
        self.client.on_open = function(c) c:send("ping") end
        self.client.on_message = function(data)
            print("tcp", data)
            self.client:close()
        end
    end
end
return P
"#
        ),
        |_, _| {},
    );
    let mut logs = until_logged(&mut p, 4);
    logs.sort();
    assert_eq!(
        logs,
        ["http  204", "peer  true", "tcp  echo ping", "ws  hello"]
    );
    let asked = String::from_utf8_lossy(&asked.join().unwrap_or_default()).into_owned();
    assert!(asked.starts_with("PUT /scores HTTP/1.1"), "{asked}");
}

/// A terrain lowered, levelled, smoothed and roughened where a script says.
#[test]
fn scripts_lower_flatten_smooth_and_roughen_terrains() {
    use umbara_scene::components::{Terrain, TerrainDataRef};
    use umbara_scene::terrain::{self, TerrainData};
    let mut p = Probe::new(
        "shaping",
        r#"local P = {}
local function h(x: number, z: number): number return Terrain.height_at(x, z) :: number end
local function f(x: number) return string.format("%.2f", x) end
function P:start()
    Terrain.raise(vector.create(8, 0, 8), 6, 4, 0)
    print(f(h(8, 8)))
    print(Terrain.lower(vector.create(8, 0, 8), 2, 1, 0), f(h(8, 8)))
    print(Terrain.flatten(vector.create(4, 0, 8), 2, 1, 1, 0), f(h(4, 8)))
    -- The pit's rim (3, the plateau round it 4) averaged with what's round it: higher.
    local rim = h(9, 8)
    print(Terrain.smooth(vector.create(8, 0, 8), 3, 1, 0), h(9, 8) > rim)
    local before = h(3, 3)
    print(Terrain.noise(vector.create(3, 0, 3), 2, 1, 1, 0), h(3, 3) ~= before)
    print(Terrain.lower(vector.create(100, 0, 100), 2, 1))
end
return P
"#,
        |scene, _| {
            let t = scene.spawn("Ground", None);
            scene.insert(
                t,
                Terrain {
                    data: TerrainDataRef::new("api-terrain"),
                    ..Default::default()
                },
            );
            terrain::provide(
                "api-terrain",
                TerrainData::new(17, Vec3::new(16.0, 10.0, 16.0), 16),
            );
        },
    );
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        [
            "4.00",
            "true  3.00",
            "true  1.00",
            "true  true",
            "true  true",
            "false"
        ]
    );
}

/// The sky's HDRI set by name; a particle system, a sound and an animation stopped.
#[test]
fn hdri_and_stopping() {
    use umbara_scene::components::{Animation, AudioSource};
    use umbara_scene::particles::ParticleSystem;
    let mut p = Probe::new(
        "stop",
        r#"local P = {}
function P:start()
    Lighting.hdri = "path:Skies/Dusk.hdr"
    print(Lighting.hdri)
    self.particles:play()
    print(self.particles.is_playing)
    self.particles:stop()
    print(self.particles.is_playing)
    self.audio:play()
    self.audio:stop()
    self.entity.animation:stop()
    print(self.entity.animation.is_playing)
end
return P
"#,
        |scene, e| {
            scene.insert(e, ParticleSystem::default());
            scene.insert(e, AudioSource::default());
            scene.insert(e, Animation::default());
        },
    );
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(logs, ["path:Skies/Dusk.hdr", "true", "false", "false"]);
    let stops =
        p.rt.take_audio_commands()
            .into_iter()
            .filter(|c| format!("{c:?}").starts_with("Stop"))
            .count();
    assert_eq!(stops, 1, "the sound was stopped");
}

/// Names that name nothing (an action, a key, a component, a layer misspelt) answer as
/// before (false, nil, 0), and say so once: a mistake made every frame isn't silent.
#[test]
fn names_of_nothing_are_warned_about_once() {
    use umbara_scene::components::Light;
    let mut p = Probe::new(
        "names",
        r#"local P = {}
function P:update()
    print(Input.held("Jumpp"), Input.pressed("Jumpp"), Input.read("Mvoe"), Input.player(2).held("Fier"))
    print(Input.key("spcae"), Input.key("space"), Input.key("Shift"), Input.key("mouse1"))
    print(self.entity:get_component("Lihgt"), self.entity:get_component("Light") ~= nil)
    print(self.entity:get_component("Rigidbody"), self.entity:get_component("Probe") ~= nil)
    print(Layers.mask("Watr", "Default"))
end
return P
"#,
        |scene, e| scene.insert(e, Light::default()),
    );
    let first = p.frame(1.0 / 60.0, &Input::default());
    let warnings: Vec<&String> = first.iter().filter(|l| l.starts_with("warn: ")).collect();
    assert_eq!(
        warnings,
        [
            "warn: Input: there's no action \"Jumpp\" in the project's input actions (Project Settings > Input): it's never pressed",
            "warn: Input: there's no action \"Mvoe\" in the project's input actions (Project Settings > Input): it's never pressed",
            "warn: Input: there's no action \"Fier\" in the project's input actions (Project Settings > Input): it's never pressed",
            "warn: Input.key: there's no key \"spcae\" (keys are named \"w\", \"space\", \"left\", \"shift\", \"f1\", \"mouse0\"…): it's never pressed",
            "warn: get_component(\"Lihgt\"): there's no component or script called that: it's always nil",
            "warn: Layers.mask: there's no layer \"Watr\" (Project Settings > Tags and Layers): it's left out",
        ],
        "{first:?}"
    );
    // A component it hasn't (Rigidbody) and a script of its own: no warning.
    let answers: Vec<&String> = first.iter().filter(|l| !l.starts_with("warn: ")).collect();
    assert_eq!(
        answers,
        [
            "false  false  0  false",
            "false  false  false  false",
            "nil  true",
            "nil  true",
            "1"
        ],
        "{first:?}"
    );
    // Said once.
    let second = p.frame(1.0 / 60.0, &Input::default());
    assert!(
        second.iter().all(|l| !l.starts_with("warn: ")),
        "{second:?}"
    );
}

/// Scripts and the page they run in: messages both ways (one kept until a script listens),
/// listeners stopped and gone with their entity, calls answered, failed and waited for; and
/// outside a page, nothing to talk to.
#[test]
fn scripts_talk_to_the_page_around_them() {
    use crate::page::tests::TestPage;
    let code = r#"local P = {}
function P:start()
    print("page", Page.available, Page.url, Page.query.level, Page.query.name)
    Page.send("ready", { level = 3, tags = { "a", "b" } })
    self.pause = Page.on("pause", function(data) print("pause", data.why) end)
    self:on_page("level", function(me, data) print("level", me == self, data) end)
    local user = Page.call("user", { id = 7 })
    user.on_done = function(c) print("user", c.ok, c.value.name) end
    Page.call("nothing", nil, { on_done = function(c) print("nothing", c.ok, c.error) end })
    self:start_coroutine(function()
        local c = Page.call("slow"):wait()
        print("waited", c.done, #c.value)
    end)
end
function P:update(dt)
    self.n = (self.n or 0) + 1
    if self.n == 2 then
        Page.on("early", function(data) print("early", data) end)
        self.pause:stop()
        print("stopped", self.pause.active)
    end
end
return P
"#;
    let mut p = Probe::new("page", code, |_, _| {});
    let page = TestPage::at("https://games.example/race/?level=3&name=Ana%20B");
    p.rt.set_page_host(Box::new(page.clone()));
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        ["page  true  https://games.example/race/?level=3&name=Ana%20B  3  Ana B"]
    );
    assert_eq!(
        *page.sent.borrow(),
        [(
            "ready".to_owned(),
            r#"{"level":3,"tags":["a","b"]}"#.to_owned()
        )]
    );
    let calls: Vec<(u64, String, String)> = page.calls.borrow().clone();
    assert_eq!(
        calls,
        [
            (1, "user".to_owned(), r#"{"id":7}"#.to_owned()),
            (2, "nothing".to_owned(), "null".to_owned()),
            (3, "slow".to_owned(), "null".to_owned()),
        ]
    );
    page.say("pause", r#"{"why":"tab"}"#);
    page.say("level", "4");
    page.say("early", r#""before""#);
    page.answer(1, Ok(r#"{"name":"Ana"}"#));
    page.answer(2, Err("no handler"));
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        [
            "pause  tab",
            "level  true  4",
            "user  true  Ana",
            "nothing  false  no handler",
            "early  before",
            "stopped  false",
        ]
    );
    page.answer(3, Ok("[1,2]"));
    page.say("pause", r#"{"why":"again"}"#);
    let logs = until_logged(&mut p, 1);
    assert_eq!(logs, ["waited  true  2"]);
    // Outside a page.
    let mut alone = Probe::new(
        "no-page",
        r#"local P = {}
function P:start()
    print(Page.available, Page.url == "", next(Page.query) == nil, App.platform ~= "web")
    Page.send("ignored", 1)
    Page.call("user").on_done = function(c) print(c.ok, c.error) end
end
return P
"#,
        |_, _| {},
    );
    // The call fails the same frame (no page to wait for).
    let logs = alone.frame(0.1, &Input::default());
    assert_eq!(
        logs,
        [
            "false  true  true  true".to_owned(),
            format!("false  {}", crate::page::NOT_IN_A_PAGE)
        ]
    );
}

/// Meshes modelled by a script: primitives, shapes made into surfaces, their changes; a
/// model and a texture saved into the project, read back as the project reads them.
#[test]
fn scripts_model_meshes_and_save_them() {
    let mut p = Probe::new(
        "modelling",
        r#"--!strict
local Maker = {}
function Maker:start()
    local _, top = Mesh.box({ size = vector.create(2, 1, 4), bevel = 0.1, segments = 2 }):bounds()
    print("box", top.x, top.z)
    local _, _, v = Mesh.plane({ size = 4, cells = 2 }):bounds()
    print("plane", v)
    local _, s = Mesh.sphere({ radius = 2, segments = 8, rings = 4 }):bounds()
    local _, c = Mesh.cylinder({ radius = 1, top_radius = 0, height = 3 }):bounds()
    local _, t = Mesh.torus({ radius = 2, tube = 0.5 }):bounds()
    print("round", s.y, c.y, t.x)
    local square = Shape.rect(2, 2)
    local _, e = Mesh.extrude(square, { depth = 3, bevel = 0.2 }):bounds()
    local low = Mesh.lathe({ vector.create(1, 0, 0), vector.create(0.5, 2, 0) }, { segments = 12 })
    local _, l = low:bounds()
    print("shapes", e.x, l.y)
    local rings = { Shape.circle(1, 8), Shape.circle(1, 8) }
    for i, q in rings[2] do
        rings[2][i] = q + vector.create(0, 0, -5)
    end
    local lo, _, tubev, tubet = Mesh.loft(rings, { closed = true }):bounds()
    print("loft", lo.z, tubev > 0, tubet)
    local path = Shape.smooth({ vector.zero, vector.create(10, 0, -10), vector.create(20, 0, -10) }, 6)
    local road = Mesh.sweep({ vector.create(-4, 0, 0), vector.create(4, 0, 0) }, path, { rolls = table.create(#path, 0), smooth = 40 })
    local data = road:get()
    print("road", #path, data ~= nil and data.normals[1].y > 0.99)
    local arc = Shape.arc(5, 0, 90, 4)
    local rounded = Shape.rounded_rect(2, 1, 0.25, 3)
    print("outlines", #arc, arc[5].y, #rounded)
    -- Changes chain, each on the mesh itself.
    local block = Mesh.box()
        :transform(vector.create(10, 0, 0), Quat.angle_axis(90, vector.create(0, 1, 0)), 2)
        :recalculate_normals(0)
        :project_uvs({ mode = "box", scale = 0.5 })
        :transform_uvs({ scale = 2, rotation = 90, offset = vector.create(1, 0, 0) })
        :unwrap_lightmap()
        :paint(Color(1, 0, 0), 0.5)
    local b = block:get()
    local blo, bhi = block:bounds()
    print("changed", math.round(blo.x), math.round(bhi.x), b ~= nil and #b.uvs2 == #b.vertices, b ~= nil and b.alphas ~= nil and b.alphas[1])
    local flipped = block:copy():flip()
    local f = flipped:get()
    print("flipped", f ~= nil and b ~= nil and f.normals[1].x == -b.normals[1].x)
    local both = Mesh.merge({ block, { mesh = Mesh.box(), position = vector.create(0, 5, 0), rotation = vector.create(0, 45, 0), scale = vector.create(1, 2, 1) } })
    local _, mhi, mv = both:bounds()
    print("merged", mhi.y, mv)
    local p2 = Mesh.cylinder():project_uvs({ mode = "cylindrical" })
    local p3 = Mesh.sphere():project_uvs({ mode = "spherical", set = 2 })
    local p4 = Mesh.plane():project_uvs({ mode = "planar", axis = "y", position = vector.create(1, 0, 0) })
    print("projected", p2 ~= nil and p3 ~= nil and p4 ~= nil)
    -- Saved into the project.
    local guid = Model.save("Models/Block", {
        { mesh = block, name = "Body", material = { name = "Red", color = Color(1, 0, 0), roughness = 0.3 }, collider = "mesh" },
        { mesh = Mesh.box(), name = "Shape", collider = "box", trigger = true, hidden = true },
    })
    print("saved", #guid)
    print("again", road:save("Models/Road.glb", { name = "Road", collider = "mesh" }) ~= guid)
    local tex = Texture.create(4, 4)
    tex:fill(Color(0.5, 0.5, 1))
    print("texture", #tex:save("Textures/Flat", { kind = "normal" }))
    print(pcall(function() Model.save("../Out.glb", { { mesh = block } }) end))
    print(pcall(function() Model.save("Models/Bad.glb", { { mesh = block, material = "Materials/None.umat" } }) end))
    print(pcall(function() Model.save("Models/Bad.glb", { { mesh = block, collider = "round" } }) end))
    print(pcall(function() Model.save("Models/Bad.glb", { { mesh = block }, { mesh = Mesh.merge({}), name = "Nothing" } }) end))
end
return Maker
"#,
        |_, _| {},
    );
    let logs = p.frame(0.1, &Input::default());
    let want = ["box  1  2", "plane  9", "round  2  3  2.5", "shapes  1  2"];
    assert_eq!(&logs[..4], want, "{logs:#?}");
    assert!(logs[4].starts_with("loft  -5  true  16"), "{}", logs[4]);
    assert!(
        logs[5].starts_with("road  ") && logs[5].ends_with("  true"),
        "{}",
        logs[5]
    );
    assert_eq!(logs[6], "outlines  5  5  16");
    assert_eq!(logs[7], "changed  9  11  true  0.5");
    assert_eq!(logs[8], "flipped  true");
    assert!(logs[9].starts_with("merged  6  "), "{}", logs[9]);
    assert_eq!(logs[10], "projected  true");
    assert_eq!(logs[11], "saved  32");
    assert_eq!(logs[12], "again  true");
    assert_eq!(logs[13], "texture  32");
    assert!(
        logs[14].contains("isn't a path under Assets"),
        "{}",
        logs[14]
    );
    assert!(logs[15].contains("there's no material at"), "{}", logs[15]);
    assert!(
        logs[16].contains("\"mesh\", \"convex\" or \"box\""),
        "{}",
        logs[16]
    );
    assert!(
        logs[17].contains("part 2 (Nothing) has no triangles"),
        "{}",
        logs[17]
    );
    let dir = std::env::temp_dir().join(format!("umbara-api-modelling-{}", std::process::id()));
    let model = umbara_assets::import::load_model(&dir.join("Assets/Models/Block.glb"));
    let Ok(model) = model else {
        unreachable!("{:?}", model.err());
    };
    assert_eq!(model.meshes.len(), 2);
    assert_eq!(model.meshes[0].material.name, "Red");
    assert!(model.nodes[2].hidden);
    assert!(model.nodes[1].collider.is_some());
    assert_eq!(model.meshes[0].data.colors[0][3], 0.5);
    assert!(dir.join("Assets/Models/Road.glb").is_file());
    let img = umbara_assets::import::load_image(&dir.join("Assets/Textures/Flat.png"));
    assert!(img.is_ok_and(|i| i.width == 4));
}

/// A part can take a project material by path: the model's import settings put it in place
/// of the part's own. Built games have no project to save into.
#[test]
fn saved_models_take_project_materials() {
    let mut p = Probe::new(
        "model-materials",
        r#"local M = {}
function M:start()
    print(#Mesh.box():save("Track/Straight", { material = "Materials/Tarmac.umat", physics_material = "Materials/Tarmac.umat", collider = "convex" }))
end
return M
"#,
        |_, _| {},
    );
    let dir =
        std::env::temp_dir().join(format!("umbara-api-model-materials-{}", std::process::id()));
    let _ = std::fs::create_dir_all(dir.join("Assets/Materials"));
    let _ = std::fs::write(dir.join("Assets/Materials/Tarmac.umat"), "()");
    let logs = p.frame(0.1, &Input::default());
    assert_eq!(logs, ["32"]);
    let meta = std::fs::read_to_string(dir.join("Assets/Track/Straight.glb.meta"));
    let tarmac = std::fs::read_to_string(dir.join("Assets/Materials/Tarmac.umat.meta"));
    let (Ok(meta), Ok(tarmac)) = (meta, tarmac) else {
        unreachable!("both written");
    };
    let guid = tarmac.split('"').nth(1).unwrap_or("none");
    assert!(meta.contains(&format!("Tarmac = \"{guid}\"")), "{meta}");
}

/// A Nav Agent sent across a navmesh baked from the scene's colliders: round a wall, over a
/// Nav Link to another floor (its scripts told), stopping there; warped; and the
/// navmesh's queries.
#[test]
fn nav_agents_walk_baked_navmeshes() {
    use umbara_scene::components::Collider;
    use umbara_scene::navigation::{NavAgent, NavLink};
    let mut p = Probe::new(
        "navigation",
        r#"local P = {}
P.crossed = 0
local function v(x, z) return vector.create(x, 0, z) end
function P:start()
    print(Navigation.is_ready())
    local path, complete = Navigation.path(v(1, 1), v(1, 9))
    print(path ~= nil and #path >= 4, complete)
    local near = Navigation.nearest(vector.create(3, 2, 3), 5) :: vector
    print(math.abs(near.y) < 0.3)
    local hit = Navigation.raycast(v(1, 1), v(1, 9))
    print(hit ~= nil and hit.normal.z < -0.5 and hit.distance > 3 and hit.distance < 4.5)
    print(Navigation.raycast(v(1, 1), v(3, 2)) == nil)
    local r = Navigation.random_point(v(2, 2), 1) :: vector
    print(vector.magnitude(vector.create(r.x - 2, 0, r.z - 2)) <= 1.01)
    print(Navigation.random_point() ~= nil)
    self.agent.destination = v(16, 8)
end
function P:on_nav_link_start(link: Entity)
    print("on the link", link.name, self.agent.on_link)
end
function P:on_nav_link_end(link: Entity)
    self.crossed += 1
    print("off the link", link.name)
end
function P:update(dt: number)
    if self.agent.arrived and self.crossed > 0 and not self.done then
        self.done = true
        local at = self.transform.world_position
        print("arrived", math.floor(at.x + 0.5), math.floor(at.z + 0.5), self.agent.reachable)
        self.agent:warp(v(15, 2))
        self.agent.destination = v(18, 2)
        self.agent:stop()
        print(self.agent.destination == nil, self.agent.remaining_distance)
    end
end
return P
"#,
        |scene, e| {
            // Two floors (x 0..8 and 10..20, z 0..10), their tops at 0, a wall across the first
            // (z 5, x 0..6), and a link over the gap.
            let solid = |scene: &mut Scene, name: &str, at: Vec3, size: Vec3| {
                let f = scene.spawn(name, None);
                scene.set_transform(
                    f,
                    Transform {
                        position: at,
                        scale: size,
                        ..Default::default()
                    },
                );
                scene.insert(f, Collider::default());
            };
            solid(
                scene,
                "Floor A",
                Vec3::new(4.0, -0.5, 5.0),
                Vec3::new(8.0, 1.0, 10.0),
            );
            solid(
                scene,
                "Floor B",
                Vec3::new(15.0, -0.5, 5.0),
                Vec3::new(10.0, 1.0, 10.0),
            );
            solid(
                scene,
                "Wall",
                Vec3::new(2.5, 1.0, 5.0),
                Vec3::new(7.0, 2.0, 1.0),
            );
            let link = scene.spawn("Jump", None);
            scene.set_transform(link, Transform::from_position(Vec3::new(7.4, 0.0, 8.0)));
            scene.insert(
                link,
                NavLink {
                    end: Vec3::new(3.2, 0.0, 0.0),
                    ..Default::default()
                },
            );
            scene.set_transform(e, Transform::from_position(Vec3::new(1.0, 0.0, 1.0)));
            scene.insert(e, NavAgent::default());
        },
    );
    let mut physics = umbara_physics::Physics::default();
    physics.sync(&p.scene);
    let Ok(mesh) = crate::navigation::bake(&p.scene, &physics) else {
        unreachable!("a navmesh")
    };
    p.rt.set_navmesh(Some(mesh));
    let mut logs = Vec::new();
    for _ in 0..50 * 15 {
        logs.extend(p.frame(1.0 / 50.0, &Input::default()));
        if logs.iter().any(|l| l.starts_with("true  ")) && logs.len() > 10 {
            break;
        }
    }
    assert!(logs.len() > 10, "{logs:?}");
    assert_eq!(
        logs[..7],
        ["true", "true  true", "true", "true", "true", "true", "true"],
        "{logs:?}"
    );
    assert_eq!(logs[7], "on the link  Jump  true", "{logs:?}");
    assert_eq!(logs[8], "off the link  Jump");
    assert_eq!(logs[9], "arrived  16  8  true");
    assert_eq!(logs[10], "true  0");
    p.frame(1.0 / 50.0, &Input::default());
    let at = p.scene.global_matrix(p.e).w_axis;
    assert!(
        (at.x - 15.0).abs() < 0.05 && (at.z - 2.0).abs() < 0.05,
        "warped: {at}"
    );
}

/// Agents with nowhere to walk say so once: a scene with no navmesh, an agent off it.
#[test]
fn nav_agents_without_a_navmesh_are_warned_about() {
    use umbara_scene::components::Collider;
    use umbara_scene::navigation::NavAgent;
    let mut p = Probe::new(
        "navigation-warn",
        "local P = {}
return P
",
        |scene, e| {
            let f = scene.spawn("Floor", None);
            scene.set_transform(
                f,
                Transform {
                    position: Vec3::new(0.0, -0.5, 0.0),
                    scale: Vec3::new(10.0, 1.0, 10.0),
                    ..Default::default()
                },
            );
            scene.insert(f, Collider::default());
            scene.set_transform(e, Transform::from_position(Vec3::new(40.0, 0.0, 0.0)));
            scene.insert(e, NavAgent::default());
        },
    );
    let mut logs = Vec::new();
    for _ in 0..5 {
        logs.extend(p.frame(1.0 / 50.0, &Input::default()));
    }
    let warned = |logs: &[String], what: &str| logs.iter().filter(|l| l.contains(what)).count();
    assert_eq!(warned(&logs, "no navmesh"), 1, "{logs:?}");
    let mut physics = umbara_physics::Physics::default();
    physics.sync(&p.scene);
    let Ok(mesh) = crate::navigation::bake(&p.scene, &physics) else {
        unreachable!("a navmesh")
    };
    p.rt.set_navmesh(Some(mesh));
    let mut logs = Vec::new();
    for _ in 0..5 {
        logs.extend(p.frame(1.0 / 50.0, &Input::default()));
    }
    assert_eq!(
        warned(&logs, "Box is nowhere near the navmesh"),
        1,
        "{logs:?}"
    );
    assert!(logs.iter().all(|l| l.starts_with("warn: ")), "{logs:?}");
}

/// A Nav Agent with a Character Controller walks through it; a Nav Obstacle moved out of
/// the way stops cutting the navmesh once it's still (its tiles baked again).
#[test]
fn nav_agents_walk_through_character_controllers_and_obstacles_carve() {
    use umbara_scene::components::{CharacterController, Collider};
    use umbara_scene::navigation::{NavAgent, NavObstacle};
    let mut p = Probe::new(
        "navigation-cc",
        r#"local P = {}
local function v(x, z) return vector.create(x, 0, z) end
local function corners() return #(Navigation.path(v(1, 5), v(19, 5)) :: { vector }) end
function P:start()
    print("around the crate", corners() > 2)
end
function P:update(dt: number)
    if Time.time > 0.5 and not self.moved then
        self.moved = Time.time
        local crate = Scene.find("Crate") :: Entity
        crate.transform.world_position = vector.create(10, 0.5, 40)
    end
    if self.moved and Time.time > self.moved + 0.6 and not self.cleared then
        self.cleared = true
        print("straight", corners())
        self.agent.destination = v(19, 5)
    end
    if self.cleared and self.agent.arrived and not self.done then
        self.done = true
        local at = self.transform.world_position
        print("arrived", math.floor(at.x + 0.5), math.floor(at.z + 0.5))
    end
end
return P
"#,
        |scene, e| {
            let floor = scene.spawn("Floor", None);
            scene.set_transform(
                floor,
                Transform {
                    position: Vec3::new(10.0, -0.5, 5.0),
                    scale: Vec3::new(20.0, 1.0, 10.0),
                    ..Default::default()
                },
            );
            scene.insert(floor, Collider::default());
            let crate_ = scene.spawn("Crate", None);
            scene.set_transform(crate_, Transform::from_position(Vec3::new(10.0, 0.5, 5.0)));
            scene.insert(
                crate_,
                NavObstacle {
                    size: Vec3::new(2.0, 1.0, 4.0),
                    ..Default::default()
                },
            );
            scene.set_transform(e, Transform::from_position(Vec3::new(1.0, 0.0, 5.0)));
            scene.insert(e, NavAgent::default());
            scene.insert(e, CharacterController::default());
        },
    );
    let mut physics = umbara_physics::Physics::default();
    physics.sync(&p.scene);
    let Ok(mesh) = crate::navigation::bake(&p.scene, &physics) else {
        unreachable!("a navmesh")
    };
    p.rt.set_navmesh(Some(mesh));
    let mut logs = Vec::new();
    for _ in 0..50 * 12 {
        logs.extend(p.frame(1.0 / 50.0, &Input::default()));
        if logs.iter().any(|l| l.starts_with("arrived")) {
            break;
        }
    }
    assert_eq!(
        logs,
        ["around the crate  true", "straight  2", "arrived  19  5"]
    );
    // On the floor all the way (the controller kept it there).
    let at = p.scene.global_matrix(p.e).w_axis;
    assert!(at.y.abs() < 0.1, "{at}");
}

/// Joints from scripts: a motor's hinge turning, what a joint holds with, and a joint made
/// to break (its scripts told, it switched off).
#[test]
fn joints_turn_hold_and_break() {
    use umbara_scene::components::{Collider, Joint, JointKind, JointMotor, RigidBody};
    let mut p = Probe::new(
        "joints",
        r#"local P = {}
P.steps = 0
function P:start()
    self.wheel = Scene.find("Wheel") :: Entity
    print(Physics.joint_position(self.entity), Physics.joint_position(nil :: any))
end
function P:physics_update(dt: number)
    self.steps += 1
    if self.steps == 30 then
        local force, torque = Physics.joint_force(self.entity)
        print("holds", math.floor(force + 0.5), torque < 0.5)
        local turned = Physics.joint_position(self.wheel) :: number
        print("turned", math.abs(turned - 90 * 30 * dt) < 3)
        self.entity:get_component("Joint").break_force = 2
    end
end
function P:on_joint_break(force: number, torque: number)
    print("broke", math.floor(force + 0.5), self.entity:get_component("Joint").enabled)
end
return P
"#,
        |scene, e| {
            let body = |scene: &mut Scene, e: Entity, y: f32, joint: Joint| {
                scene.set_transform(e, Transform::from_position(Vec3::new(0.0, y, 0.0)));
                scene.insert(e, RigidBody::default());
                scene.insert(
                    e,
                    Collider {
                        fit_to_mesh: false,
                        ..Default::default()
                    },
                );
                scene.insert(e, joint);
            };
            body(
                scene,
                e,
                5.0,
                Joint {
                    anchor: Vec3::new(0.0, 1.0, 0.0),
                    break_force: 1000.0,
                    ..Default::default()
                },
            );
            let wheel = scene.spawn("Wheel", None);
            body(
                scene,
                wheel,
                -5.0,
                Joint {
                    kind: JointKind::Hinge,
                    axis: Vec3::Y,
                    motor: JointMotor::Speed,
                    motor_speed: 90.0,
                    ..Default::default()
                },
            );
        },
    );
    let mut logs = Vec::new();
    for _ in 0..60 {
        logs.extend(p.frame(1.0 / 50.0, &Input::default()));
    }
    assert_eq!(
        logs,
        [
            "nil  nil",
            "holds  10  true",
            "turned  true",
            "broke  10  false"
        ]
    );
    assert!(p.scene.transform(p.e).position.y < 4.9, "falls");
}
