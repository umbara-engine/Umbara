//! The editor's commands driven as a person would, from the keyboard and the menus: a new
//! scene, Move To View and Align With View, Generate LODs, maximizing a panel, the Window
//! shortcuts, a prefab field's Revert, closing the project and opening it again from the
//! home screen.

mod common;

use common::*;
use egui::{Key, Modifiers};

/// File > New Scene: a new scene, not saved anywhere yet, with a camera and a light (the
/// changes to the old one asked about first).
#[test]
fn new_scenes_are_made() {
    let (mut h, dir) = editor("new-scene");
    h.state_mut().scene_mut().spawn("Only In The Old One", None);
    frames(&mut h, 2);
    assert_eq!(h.state().scene_title(), "Main");
    menu(&mut h, &["File", "New Scene"]);
    frames(&mut h, 3);
    if shows(&h, "Don't Save") {
        click_label(&mut h, "Don't Save");
        frames(&mut h, 3);
    }
    let s = h.state().scene();
    assert!(s.find("Only In The Old One").is_none(), "not the old one");
    assert!(s.find("Main Camera").is_some() && s.find("Directional Light").is_some());
    assert_eq!(h.state().scene_title(), "", "not saved yet");
    let _ = std::fs::remove_dir_all(dir);
}

/// Move To View puts the Cube where the Scene view looks; Align With View turns it as the
/// view's camera is turned.
#[test]
fn entities_move_to_and_align_with_the_view() {
    let (mut h, dir) = editor("to-view");
    {
        let s = h.state_mut().scene_mut();
        if let Some(e) = s.find("Cube") {
            s.set_transform(
                e,
                umbara_scene::components::Transform::from_position(glam::Vec3::new(6.0, 0.5, 4.0)),
            );
        }
    }
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    keys(&mut h, Modifiers::COMMAND | Modifiers::ALT, Key::F);
    let (pivot, _) = h.state().scene_view_pivot();
    assert!(
        position(&h, "Cube").distance(pivot) < 1e-3,
        "moved to the view"
    );
    keys(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::F);
    let rot = {
        let s = h.state().scene();
        s.find("Cube").map(|e| s.transform(e).rotation)
    };
    let Some(rot) = rot else { unreachable!() };
    assert!(
        rot.angle_between(glam::Quat::IDENTITY) > 0.1,
        "turned as the view"
    );
    ctrl(&mut h, Key::Z);
    ctrl(&mut h, Key::Z);
    assert_ne!(position(&h, "Cube"), pivot, "both undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// Entity > Generate LODs gives the Cube a LOD Group.
#[test]
fn lods_are_generated_for_the_selection() {
    use umbara_scene::components::LodGroup;
    let (mut h, dir) = editor("lods");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    menu(&mut h, &["Entity", "Generate LODs"]);
    frames(&mut h, 3);
    let s = h.state().scene();
    let has = s.find("Cube").is_some_and(|e| s.has::<LodGroup>(e));
    assert!(has, "a LOD Group");
    let _ = std::fs::remove_dir_all(dir);
}

/// Shift+Space over the Scene view maximizes it; again puts the panels back.
#[test]
fn panels_are_maximized_and_back() {
    let (mut h, dir) = editor("maximize");
    let width = |h: &H| h.state().scene_view_rect().map_or(0.0, |r| r.width());
    let before = width(&h);
    let c = on_screen(&h, position(&h, "Cube"));
    h.event(egui::Event::PointerMoved(c));
    keys(&mut h, Modifiers::SHIFT, Key::Space);
    frames(&mut h, 2);
    assert!(width(&h) > before + 200.0, "the whole window");
    let c = on_screen(&h, position(&h, "Cube"));
    h.event(egui::Event::PointerMoved(c));
    keys(&mut h, Modifiers::SHIFT, Key::Space);
    frames(&mut h, 2);
    assert!((width(&h) - before).abs() < 2.0, "back");
    let _ = std::fs::remove_dir_all(dir);
}

/// Ctrl+2 shows the Game view, Ctrl+1 the Scene view, Ctrl+Shift+C the Console.
#[test]
fn window_shortcuts_show_their_panels() {
    let (mut h, dir) = editor("window-keys");
    ctrl(&mut h, Key::Num2);
    assert_eq!(h.state().shown_tabs().0, "Game");
    ctrl(&mut h, Key::Num1);
    assert_eq!(h.state().shown_tabs().0, "Scene");
    ctrl_shift(&mut h, Key::C);
    assert_eq!(h.state().shown_tabs().1, "Console");
    let _ = std::fs::remove_dir_all(dir);
}

/// A prefab instance's changed field: its row's menu Revert gives it the prefab's value back.
#[test]
fn prefab_fields_are_reverted_from_their_row() {
    use umbara_scene::components::MeshRenderer;
    let (mut h, dir) = editor("revert-field");
    if h.state_mut().make_prefab("Cube").is_none() {
        unreachable!()
    }
    frames(&mut h, 2);
    let cube = h
        .state()
        .scene()
        .find("Cube")
        .unwrap_or_else(|| unreachable!());
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    if let Some(mut m) = h.state().scene().get::<MeshRenderer>(cube) {
        m.cast_shadows = false;
        h.state_mut().scene_mut().insert(cube, m);
    }
    frames(&mut h, 3);
    let row = in_inspector(&h, "Cast Shadows");
    right_click(&mut h, row);
    let p = at(&h, "Revert");
    click(&mut h, p);
    frames(&mut h, 2);
    let shadows = h
        .state()
        .scene()
        .get::<MeshRenderer>(cube)
        .map(|m| m.cast_shadows);
    assert_eq!(shadows, Some(true), "the prefab's value");
    let _ = std::fs::remove_dir_all(dir);
}

/// File > Close Project shows the home screen, the project at the top of Recent; a click on
/// it opens it again.
#[test]
fn projects_are_closed_and_opened_from_home() {
    let (mut h, dir) = editor("home");
    menu(&mut h, &["File", "Close Project"]);
    frames(&mut h, 3);
    assert!(h.state().project_root().is_none(), "closed");
    assert!(shows(&h, "Create") && shows(&h, "Open"), "the home screen");
    let p = at(&h, "Test");
    click(&mut h, p);
    for _ in 0..600 {
        if h.state().project_root().is_some() && !h.state().is_loading() {
            break;
        }
        frames(&mut h, 1);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(h.state().project_root(), Some(root(&dir)));
    let _ = std::fs::remove_dir_all(dir);
}
