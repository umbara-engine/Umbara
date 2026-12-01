//! Interactions inside the editors, driven as a person would: an Animator transition drawn
//! from one state to another, a UI button's On Click call added and removed, an input
//! binding added, a prefab edited in prefab mode and its instance following.

mod common;

use std::path::Path;

use common::*;
use egui::Key;
use egui_kittest::kittest::Queryable;

/// Two states made on the Animator's canvas; Make Transition on the first, then a click on
/// the second: a transition between them, saved.
#[test]
fn animator_transitions_are_drawn_between_states() {
    let (mut h, dir) = editor("animator-transition");
    assert!(h.state_mut().select("Cube"));
    h.state_mut().open_animator_tab();
    frames(&mut h, 3);
    click_label(&mut h, "Create Animator Controller");
    frames(&mut h, 3);
    for (x, y) in [(690.0, 420.0), (900.0, 560.0)] {
        right_click(&mut h, point(x, y));
        let p = at(&h, "Create State");
        click(&mut h, p);
        frames(&mut h, 2);
    }
    let file = root(&dir).join("Assets/Animations/Cube.uanimator");
    let read = |p: &Path| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| umbara_scene::animator::AnimatorController::from_ron(&t).ok())
    };
    let names: Vec<String> = read(&file)
        .map(|c| c.states.iter().map(|s| s.name.clone()).collect())
        .unwrap_or_default();
    assert_eq!(names.len(), 2, "{names:?}");
    let first = at(&h, &names[0]);
    let before = positions(&h, "Make Transition");
    right_click(&mut h, first);
    let p = appeared(&h, "Make Transition", &before);
    click(&mut h, p);
    let second = at(&h, &names[1]);
    click(&mut h, second);
    frames(&mut h, 2);
    let transitions: Vec<(String, String)> = read(&file)
        .map(|c| {
            c.transitions
                .iter()
                .map(|t| (t.from.clone(), t.to.clone()))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(transitions, [(names[0].clone(), names[1].clone())]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A UI button's On Click list: a call added from the Inspector, then removed.
#[test]
fn button_calls_are_added_and_removed() {
    use umbara_scene::components::UiButton;
    let (mut h, dir) = editor("button-calls");
    h.state_mut().create_entity(umbara_editor::Create::Button);
    frames(&mut h, 3);
    let calls = |h: &H| {
        let s = h.state().scene();
        s.find("Button")
            .and_then(|e| s.get::<UiButton>(e))
            .map_or(0, |b| b.on_click.len())
    };
    assert_eq!(calls(&h), 0);
    let add = in_inspector(&h, "Add a function to call");
    click(&mut h, add);
    assert_eq!(calls(&h), 1, "added");
    let remove = in_inspector(&h, "Remove");
    click(&mut h, remove);
    assert_eq!(calls(&h), 0, "removed");
    let _ = std::fs::remove_dir_all(dir);
}

/// The Input Actions window: an action's + adds a binding to it, saved.
#[test]
fn input_bindings_are_added() {
    let (mut h, dir) = editor("input-binding");
    let file = root(&dir).join("Assets/Settings/Input.uinput");
    let bindings = |p: &Path| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| umbara_script::InputActions::from_ron(&t).ok())
            .and_then(|a| {
                a.maps
                    .first()
                    .and_then(|m| m.actions.first())
                    .map(|a| a.bindings.len())
            })
            .unwrap_or(0)
    };
    let before = bindings(&file);
    let p = folder_item(&h, "Settings");
    double_click(&mut h, p);
    frames(&mut h, 2);
    let p = folder_item(&h, "Input.uinput");
    double_click(&mut h, p);
    frames(&mut h, 3);
    // The first action's + (the topmost).
    let plus = h
        .query_all_by_label("Add a binding")
        .map(|n| n.rect().center())
        .min_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!("each action has its +"));
    click(&mut h, plus);
    // Its menu: a binding of one control.
    let q = at(&h, "Add Binding");
    click(&mut h, q);
    frames(&mut h, 2);
    assert_eq!(bindings(&file), before + 1, "added and saved");
    let _ = std::fs::remove_dir_all(dir);
}

/// An item of the Project panel's file area.
fn folder_item(h: &H, label: &str) -> egui::Pos2 {
    let inspector = h.state().inspector_rect();
    h.query_all_by_label(label)
        .map(|n| n.rect().center())
        .filter(|p| p.x > 280.0 && !inspector.is_some_and(|r| r.contains(*p)))
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!("no {label} in the Project panel"))
}

/// A prefab opened in prefab mode (a double-click on it): a child made there is saved to
/// the prefab when going back, and its instance in the scene has it too.
#[test]
fn prefabs_are_edited_in_prefab_mode() {
    let (mut h, dir) = editor("prefab-mode");
    let Some(prefab) = h.state_mut().make_prefab("Cube") else {
        unreachable!()
    };
    frames(&mut h, 2);
    let name = prefab
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // The scene changed (the Cube became an instance): saved first.
    ctrl(&mut h, Key::S);
    let p = folder_item(&h, &name);
    double_click(&mut h, p);
    frames(&mut h, 4);
    assert!(
        h.state().scene().find("Ground").is_none(),
        "only the prefab shows"
    );
    // A child made from the Hierarchy's row menu: Create Child > Create Empty.
    let row = in_hierarchy(&h, "Cube");
    right_click(&mut h, row);
    let p = at(&h, "Create Child ⏵");
    h.event(egui::Event::PointerMoved(p));
    frames(&mut h, 3);
    let q = at(&h, "Create Empty");
    click(&mut h, q);
    frames(&mut h, 3);
    click_label(&mut h, "Back to the scene");
    frames(&mut h, 6);
    if shows(&h, "Save") {
        click_label(&mut h, "Save");
        frames(&mut h, 4);
    }
    let text = std::fs::read_to_string(&prefab).unwrap_or_default();
    assert!(
        text.matches("name:").count() >= 2,
        "the child saved in the prefab: {text}"
    );
    let s = h.state().scene();
    assert!(s.find("Ground").is_some(), "back in the scene");
    let cube = s.find("Cube").unwrap_or_else(|| unreachable!());
    let has = !s.children(cube).is_empty();
    assert!(has, "the instance follows");
    let _ = std::fs::remove_dir_all(dir);
}
