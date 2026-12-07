//! The start and the game: a new project made from the home screen, and a UI button pressed
//! in the Game view while playing (its On Click script answering).

mod common;

use common::*;
use egui::Key;

/// A newer release shows as a pill on the play bar; its menu skips that version, and an
/// older or equal one shows nothing.
#[test]
fn newer_releases_show_on_the_play_bar() {
    let (mut h, dir) = editor("update-pill");
    // The tests' editor has no storage, so it never asks GitHub itself.
    assert!(!shows(&h, "v99.0.0 available"));
    let page = "https://github.com/umbara-engine/Umbara/releases/tag/v0.0.1";
    h.state_mut().learn_release("0.0.1", page);
    frames(&mut h, 2);
    assert!(!shows(&h, "v0.0.1 available"));
    let page = "https://github.com/umbara-engine/Umbara/releases/tag/v99.0.0";
    h.state_mut().learn_release("99.0.0", page);
    frames(&mut h, 2);
    let pill = at(&h, "v99.0.0 available");
    // At the right of the play bar, past Play, Pause and Step.
    assert!(pill.x > 1600.0 * 0.75, "{pill:?}");
    click_label(&mut h, "v99.0.0 available");
    assert!(shows(&h, "Open the Release Page"));
    click_label(&mut h, "Skip This Version");
    frames(&mut h, 2);
    assert!(!shows(&h, "v99.0.0 available"));
    let _ = std::fs::remove_dir_all(dir);
}

/// Close the project, then Create on the home screen: named, in a folder given, it opens.
#[test]
fn new_projects_are_made_from_home() {
    let (mut h, dir) = editor("new-project");
    menu(&mut h, &["File", "Close Project"]);
    frames(&mut h, 3);
    let before = positions(&h, "Create");
    click_label(&mut h, "Create");
    frames(&mut h, 2);
    assert!(shows(&h, "New Project"), "its dialog");
    // The name is ready to be typed over.
    type_text(&mut h, "Demo");
    h.state_mut().set_new_project_location(&dir);
    frames(&mut h, 2);
    let create = appeared(&h, "Create", &before);
    click(&mut h, create);
    for _ in 0..600 {
        if h.state().project_root().is_some() && !h.state().is_loading() {
            break;
        }
        frames(&mut h, 1);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(h.state().project_root(), Some(dir.join("Demo")));
    assert!(dir.join("Demo/umbara.toml").is_file());
    let _ = std::fs::remove_dir_all(dir);
}

/// A button on a canvas, its On Click calling a script's function: pressed in the Game view
/// while playing, the script logs.
#[test]
fn ui_buttons_are_pressed_in_the_game_view() {
    use umbara_scene::components::{EventCall, Scripts, UiButton};
    let (mut h, dir) = editor("game-button");
    let script = root(&dir).join("Assets/Scripts/Door.luau");
    let _ = std::fs::write(
        &script,
        "local Door = GameScript()\nfunction Door:open()\n    Log.info(\"opened\")\nend\nreturn Door\n",
    );
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.state_mut().create_entity(umbara_editor::Create::Button);
    frames(&mut h, 3);
    h.state_mut().drop_asset_on(&script, "Button");
    frames(&mut h, 2);
    {
        let s = h.state_mut().scene_mut();
        let Some(b) = s.find("Button") else {
            unreachable!()
        };
        let id = s.id(b);
        if let Some(mut button) = s.get::<UiButton>(b) {
            button.on_click.push(EventCall {
                target: id,
                function: "open".into(),
                ..Default::default()
            });
            s.insert(b, button);
        }
        assert!(s.get::<Scripts>(b).is_some());
    }
    frames(&mut h, 2);
    ctrl(&mut h, Key::Num2);
    ctrl(&mut h, Key::P);
    frames(&mut h, 6);
    let Some(p) = h.state().game_point_of("Button") else {
        unreachable!("the button shows in the Game view")
    };
    click(&mut h, p);
    frames(&mut h, 4);
    let logs = h.state().console_lines();
    assert!(logs.iter().any(|l| l.contains("opened")), "{logs:?}");
    ctrl(&mut h, Key::P);
    let _ = std::fs::remove_dir_all(dir);
}

/// Undo and redo while playing: the game's own moves (a selected cube falling) aren't edits;
/// a rename made in Play is undone and redone; Stop brings back the editor's history, as it
/// does the scene.
#[test]
fn undo_and_redo_work_while_playing() {
    use egui::Modifiers;
    use umbara_scene::components::RigidBody;
    let (mut h, dir) = editor("play-undo");
    {
        let s = h.state_mut().scene_mut();
        let Some(c) = s.find("Cube") else {
            unreachable!("a new scene has a cube")
        };
        s.insert(c, RigidBody::default());
    }
    frames(&mut h, 3);
    let edits = h.state().history().undo_actions().count();
    ctrl(&mut h, Key::P);
    frames(&mut h, 6);
    assert!(h.state().is_playing());
    let row = in_hierarchy(&h, "Cube");
    click(&mut h, row);
    frames(&mut h, 40);
    assert_eq!(
        h.state().history().undo_actions().count(),
        0,
        "the cube fell, selected: not an edit"
    );
    let row = in_hierarchy(&h, "Cube");
    right_click(&mut h, row);
    let p = at(&h, "Rename");
    click(&mut h, p);
    keys(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "Falling");
    press(&mut h, Key::Enter);
    frames(&mut h, 3);
    assert!(
        h.state().scene().find("Falling").is_some(),
        "renamed in Play"
    );
    ctrl(&mut h, Key::Z);
    frames(&mut h, 2);
    assert!(h.state().scene().find("Cube").is_some(), "undone in Play");
    ctrl(&mut h, Key::Y);
    frames(&mut h, 2);
    assert!(
        h.state().scene().find("Falling").is_some(),
        "redone in Play"
    );
    ctrl(&mut h, Key::P);
    frames(&mut h, 3);
    assert!(!h.state().is_playing());
    assert!(
        h.state().scene().find("Cube").is_some(),
        "Play's changes gone"
    );
    assert_eq!(
        h.state().history().undo_actions().count(),
        edits,
        "the editor's history back"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// While playing, the Inspector shows a script's fields as the game has them (a count it
/// raises each frame), and a field edited there (the step) is what the script reads from its
/// next update on; Stop brings the scene's values back.
#[test]
fn script_fields_are_live_while_playing() {
    use umbara_scene::components::{ScriptValue, Scripts};
    let (mut h, dir) = editor("live-fields");
    let script = root(&dir).join("Assets/Scripts/Counter.luau");
    let _ = std::fs::write(
        &script,
        "--!strict\nlocal Counter = GameScript()\nCounter.count = 0\nCounter.step = 1\n\
         function Counter:update(dt: number)\n    self.count += self.step\nend\nreturn Counter\n",
    );
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.state_mut().drop_asset_on(&script, "Cube");
    frames(&mut h, 2);
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let field = |h: &H, name: &str| -> Option<f64> {
        let s = h.state().scene();
        let scripts = s.get::<Scripts>(s.find("Cube")?)?;
        match scripts.slots.first()?.field(name)? {
            ScriptValue::Number(n) => Some(*n),
            _ => None,
        }
    };
    ctrl(&mut h, Key::P);
    frames(&mut h, 10);
    let a = field(&h, "count").unwrap_or(0.0);
    frames(&mut h, 5);
    let b = field(&h, "count").unwrap_or(0.0);
    assert!(
        a > 0.0 && b > a,
        "the count the script raises shows: {a} then {b}"
    );
    // Edited as the Inspector edits it: the scene's field.
    {
        let s = h.state_mut().scene_mut();
        let Some(cube) = s.find("Cube") else {
            unreachable!()
        };
        if let Some(mut scripts) = s.get::<Scripts>(cube) {
            scripts.slots[0].set_field("step", ScriptValue::Number(100.0));
            s.insert(cube, scripts);
        }
    }
    frames(&mut h, 2);
    let c = field(&h, "count").unwrap_or(0.0);
    frames(&mut h, 1);
    let d = field(&h, "count").unwrap_or(0.0);
    assert_eq!(field(&h, "step"), Some(100.0), "the edit stays");
    assert!(
        d - c >= 100.0,
        "the script counts by the edited step: {c} then {d}"
    );
    ctrl(&mut h, Key::P);
    frames(&mut h, 3);
    assert_eq!(field(&h, "count"), None, "the scene as it was before Play");
    let _ = std::fs::remove_dir_all(dir);
}

/// Frame generation while playing: with 2x (a script asks for it), the game moves on one
/// editor frame in two and the frames made are shown on the others; its input isn't lost
/// meanwhile. Off again, it moves on every frame.
#[test]
fn frame_generation_works_in_play() {
    use umbara_scene::components::{ScriptValue, Scripts};
    let Some((mut h, dir)) = editor_with_gpu("play-fg") else {
        eprintln!("no GPU: frame generation in Play not tried");
        return;
    };
    let script = root(&dir).join("Assets/Scripts/Counter.luau");
    let _ = std::fs::write(
        &script,
        r#"--!strict
local Counter = GameScript()
Counter.count = 0
Counter.mode = "2x"
Counter.space = 0
function Counter:update(dt: number)
    Graphics.frame_generation = self.mode :: any
    self.count += 1
    if Input.key_pressed("space") then
        self.space += 1
    end
end
return Counter
"#,
    );
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.state_mut().drop_asset_on(&script, "Cube");
    frames(&mut h, 2);
    let field = |h: &H, name: &str| -> f64 {
        let s = h.state().scene();
        let n = s
            .find("Cube")
            .and_then(|c| s.get::<Scripts>(c))
            .and_then(|sc| match sc.slots.first()?.field(name)? {
                ScriptValue::Number(n) => Some(*n),
                _ => None,
            });
        n.unwrap_or(-1.0)
    };
    ctrl(&mut h, Key::P);
    frames(&mut h, 12);
    assert!(h.state().is_playing());
    let a = field(&h, "count");
    frames(&mut h, 20);
    let b = field(&h, "count");
    assert_eq!(b - a, 10.0, "2x: one editor frame in two moves the game on");
    // A key pressed on a frame the game doesn't see still reaches it.
    for _ in 0..2 {
        h.key_press(Key::Space);
        step(&mut h);
    }
    frames(&mut h, 2);
    assert_eq!(field(&h, "space"), 2.0, "both presses seen");
    // Off: every frame.
    {
        let s = h.state_mut().scene_mut();
        let Some(cube) = s.find("Cube") else {
            unreachable!()
        };
        if let Some(mut scripts) = s.get::<Scripts>(cube) {
            scripts.slots[0].set_field("mode", ScriptValue::Text("Off".to_owned()));
            s.insert(cube, scripts);
        }
    }
    frames(&mut h, 6);
    let c = field(&h, "count");
    frames(&mut h, 10);
    assert_eq!(field(&h, "count") - c, 10.0, "off: every frame");
    ctrl(&mut h, Key::P);
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether the editor asked for its next frame at once (not waiting for input or a while).
fn repaints_at_once(h: &H) -> bool {
    h.output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .is_some_and(|v| v.repaint_delay.is_zero())
}

/// While the game is paused, the editor waits for input instead of drawing frame after
/// frame; going on, it draws again.
#[test]
fn paused_play_waits_for_input() {
    let (mut h, dir) = editor("play-paused");
    ctrl(&mut h, Key::P);
    frames(&mut h, 4);
    assert!(h.state().is_playing());
    assert!(repaints_at_once(&h), "playing: frame after frame");
    ctrl_shift(&mut h, Key::P);
    frames(&mut h, 4);
    assert!(
        !repaints_at_once(&h),
        "paused: {:?}",
        h.ctx.repaint_causes()
    );
    ctrl_shift(&mut h, Key::P);
    frames(&mut h, 2);
    assert!(repaints_at_once(&h), "going on");
    ctrl(&mut h, Key::P);
    let _ = std::fs::remove_dir_all(dir);
}

/// Bakes and Apply to Prefab wait for the game to stop (what Play changes doesn't stay):
/// they say so, and the prefab's file stays as it was.
#[test]
fn bakes_and_apply_to_prefab_wait_for_play_to_stop() {
    let (mut h, dir) = editor("play-bake");
    let Some(prefab) = h.state_mut().make_prefab("Cube") else {
        unreachable!("the cube becomes a prefab");
    };
    frames(&mut h, 3);
    let made = std::fs::read_to_string(&prefab).unwrap_or_default();
    ctrl(&mut h, Key::P);
    frames(&mut h, 4);
    assert!(h.state().is_playing());
    let baked = h.state_mut().bake_lightmaps();
    assert!(
        baked
            .as_ref()
            .is_err_and(|e| e.starts_with("Stop the game")),
        "{baked:?}"
    );
    {
        let s = h.state_mut().scene_mut();
        let Some(cube) = s.find("Cube") else {
            unreachable!()
        };
        if let Some(mut mr) = s.get::<umbara_scene::components::MeshRenderer>(cube) {
            mr.color = umbara_scene::components::Color::rgb(1.0, 0.0, 0.0);
            s.insert(cube, mr);
        }
    }
    h.state_mut().apply_instance("Cube");
    frames(&mut h, 2);
    assert_eq!(std::fs::read_to_string(&prefab).unwrap_or_default(), made);
    let errors = h.state().console_errors();
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with("Stop the game before applying")),
        "{errors:?}"
    );
    ctrl(&mut h, Key::P);
    let _ = std::fs::remove_dir_all(dir);
}
