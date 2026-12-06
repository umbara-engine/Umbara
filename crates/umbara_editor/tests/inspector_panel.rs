//! The Inspector driven as a person would: adding components (searched or by category),
//! the components' menus (copy, paste values, reset, remove, move), typing into fields,
//! renaming, editing several entities at once.

mod common;

use common::*;
use egui::{Key, Modifiers, vec2};
use umbara_scene::components::{Collider, MeshRenderer, RigidBody};

fn cube(h: &H) -> umbara_scene::Entity {
    h.state()
        .scene()
        .find("Cube")
        .unwrap_or_else(|| unreachable!("the Cube"))
}

fn has<T: Send + Sync + 'static>(h: &H, name: &str) -> bool {
    let s = h.state().scene();
    s.find(name).is_some_and(|e| s.has::<T>(e))
}

/// Opens a component's menu (right-click on its header) and picks `item`.
fn component_menu(h: &mut H, component: &str, item: &str) {
    let p = in_inspector(h, component);
    right_click(h, p);
    let q = at(h, item);
    click(h, q);
    frames(h, 2);
}

/// Types `text` into the field at `p` (a click, all of it selected, Enter).
fn type_into(h: &mut H, p: egui::Pos2, text: &str) {
    click(h, p);
    keys(h, Modifiers::COMMAND, Key::A);
    type_text(h, text);
    press(h, Key::Enter);
}

/// The first value field on the row labelled `label` (its x field, for a vector).
fn field_of(h: &H, label: &str) -> egui::Pos2 {
    let row = in_inspector(h, label);
    let r = h
        .state()
        .inspector_rect()
        .unwrap_or_else(|| unreachable!("the Inspector shows"));
    // Values start at the value column (about 40% across); a vector's x field is the
    // first third of it.
    egui::pos2(r.left() + r.width() * 0.5, row.y)
}

/// Add Component, searched: typing a name lists it; a click adds it, undoably.
#[test]
fn components_are_added_from_the_search() {
    let (mut h, dir) = editor("add-search");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let p = in_inspector(&h, "Add Component");
    click(&mut h, p);
    type_text(&mut h, "rigid");
    let q = at(&h, "Rigid Body");
    click(&mut h, q);
    assert!(has::<RigidBody>(&h, "Cube"), "added");
    ctrl(&mut h, Key::Z);
    assert!(!has::<RigidBody>(&h, "Cube"), "undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// Add Component by category: Physics > Rigid Body.
#[test]
fn components_are_added_from_their_category() {
    let (mut h, dir) = editor("add-category");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let p = in_inspector(&h, "Add Component");
    click(&mut h, p);
    let q = at(&h, "Physics ⏵");
    h.event(egui::Event::PointerMoved(q));
    frames(&mut h, 3);
    let r = at(&h, "Rigid Body");
    click(&mut h, r);
    assert!(has::<RigidBody>(&h, "Cube"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A component's menu: Copy Component, then Paste Component Values on another entity's;
/// Remove Component; Reset; all undoable.
#[test]
fn component_menus_copy_paste_remove_and_reset() {
    let (mut h, dir) = editor("component-menu");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    component_menu(&mut h, "Mesh Renderer", "Copy Component");
    assert!(h.state_mut().select("Ground"));
    frames(&mut h, 2);
    component_menu(&mut h, "Mesh Renderer", "Paste Component Values");
    let mesh = |h: &H, name: &str| {
        let s = h.state().scene();
        s.find(name)
            .and_then(|e| s.get::<MeshRenderer>(e))
            .map(|m| m.mesh.0)
    };
    assert_eq!(mesh(&h, "Ground"), mesh(&h, "Cube"), "pasted");
    ctrl(&mut h, Key::Z);
    assert_ne!(mesh(&h, "Ground"), mesh(&h, "Cube"), "undone");

    // Remove.
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    assert!(has::<Collider>(&h, "Cube"));
    component_menu(&mut h, "Collider", "Remove Component");
    assert!(!has::<Collider>(&h, "Cube"), "removed");
    ctrl(&mut h, Key::Z);
    assert!(has::<Collider>(&h, "Cube"), "back");

    // Reset: the values a new one has.
    {
        let e = cube(&h);
        let s = h.state_mut().scene_mut();
        if let Some(mut m) = s.get::<MeshRenderer>(e) {
            m.cast_shadows = false;
            s.insert(e, m);
        }
    }
    frames(&mut h, 2);
    component_menu(&mut h, "Mesh Renderer", "Reset");
    let shadows = h
        .state()
        .scene()
        .get::<MeshRenderer>(cube(&h))
        .map(|m| m.cast_shadows);
    assert_eq!(shadows, Some(true));
    let _ = std::fs::remove_dir_all(dir);
}

/// Move Down puts a component under the next.
#[test]
fn components_move_down_and_up() {
    let (mut h, dir) = editor("component-order");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let above = |h: &H, a: &str, b: &str| in_inspector(h, a).y < in_inspector(h, b).y;
    assert!(above(&h, "Mesh Renderer", "Collider"));
    component_menu(&mut h, "Mesh Renderer", "Move Down");
    assert!(above(&h, "Collider", "Mesh Renderer"), "moved down");
    component_menu(&mut h, "Mesh Renderer", "Move Up");
    assert!(above(&h, "Mesh Renderer", "Collider"), "and up");
    let _ = std::fs::remove_dir_all(dir);
}

/// A number typed into the Position x field moves the Cube there; undo puts it back.
#[test]
fn numbers_are_typed_into_fields() {
    let (mut h, dir) = editor("type-number");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let before = position(&h, "Cube");
    let p = field_of(&h, "Position");
    type_into(&mut h, p, "3.5");
    assert_eq!(position(&h, "Cube").x, 3.5);
    ctrl(&mut h, Key::Z);
    assert_eq!(position(&h, "Cube"), before);
    // An expression: what's there, doubled.
    let p = field_of(&h, "Position");
    type_into(&mut h, p, "2+2");
    assert_eq!(position(&h, "Cube").x, 4.0);
    let _ = std::fs::remove_dir_all(dir);
}

/// The name field renames the entity.
#[test]
fn entities_are_renamed_in_the_inspector() {
    let (mut h, dir) = editor("rename-inspector");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    // The name field: on top, above the Tag row.
    let tag = in_inspector(&h, "Tag");
    let r = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    let p = egui::pos2(r.left() + r.width() * 0.45, tag.y - 31.0);
    type_into(&mut h, p, "Box");
    assert!(h.state().scene().find("Box").is_some());
    ctrl(&mut h, Key::Z);
    assert!(h.state().scene().find("Cube").is_some(), "undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// With two entities selected, a field typed into changes both.
#[test]
fn several_entities_are_edited_at_once() {
    let (mut h, dir) = editor("multi-edit");
    assert!(h.state_mut().select("Cube"));
    assert!(h.state_mut().select_also("Ground"));
    frames(&mut h, 2);
    let p = field_of(&h, "Position");
    // Its y field: the second third of the value column.
    let r = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    let y_field = egui::pos2(p.x + r.width() * 0.2, p.y);
    type_into(&mut h, y_field, "2");
    assert_eq!(position(&h, "Cube").y, 2.0);
    assert_eq!(position(&h, "Ground").y, 2.0);
    let _ = std::fs::remove_dir_all(dir);
}

/// The Mesh field opens the chooser; searching and picking Sphere gives the Cube a sphere.
#[test]
fn assets_are_picked_in_the_chooser() {
    let (mut h, dir) = editor("asset-chooser");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let field = in_inspector(&h, "Mesh: Cube");
    click(&mut h, field);
    assert!(shows(&h, "Sphere"), "the chooser lists the shapes");
    type_text(&mut h, "sphe");
    assert!(!shows(&h, "Capsule"), "filtered");
    let q = at(&h, "Sphere");
    click(&mut h, q);
    let mesh = h
        .state()
        .scene()
        .get::<MeshRenderer>(cube(&h))
        .map(|m| m.mesh.0);
    assert_eq!(mesh.as_deref(), Some("builtin:sphere"));
    ctrl(&mut h, Key::Z);
    let mesh = h
        .state()
        .scene()
        .get::<MeshRenderer>(cube(&h))
        .map(|m| m.mesh.0);
    assert_eq!(mesh.as_deref(), Some("builtin:cube"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A component's tick in its header turns it off (undoably).
#[test]
fn components_are_switched_off_in_their_header() {
    let (mut h, dir) = editor("component-enabled");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let header = in_inspector(&h, "Mesh Renderer");
    let r = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    click(&mut h, egui::pos2(r.left() + 54.0, header.y));
    let on = |h: &H| {
        h.state()
            .scene()
            .get::<MeshRenderer>(cube(h))
            .map(|m| m.enabled)
    };
    assert_eq!(on(&h), Some(false), "off");
    ctrl(&mut h, Key::Z);
    assert_eq!(on(&h), Some(true), "undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// A profile's reflections are one section, screen-space or traced: its Tracing picks which,
/// and the screen's march's own settings show only for the screen's.
#[test]
fn reflections_offer_tracing() {
    use umbara_scene::components::PostProfile;
    use umbara_scene::settings::ReflectionTracing;
    let (mut h, dir) = editor("reflections");
    let file = root(&dir).join("Assets/Settings/Post Process.upost");
    let mut p = PostProfile::default();
    p.set_effect("reflections", true);
    let _ = std::fs::write(&file, p.to_ron());
    frames(&mut h, 4);
    assert!(h.state_mut().select("Post Process Volume"));
    frames(&mut h, 4);
    assert!(shows(&h, "Reflections") && !shows(&h, "Screen Space Reflections"));
    assert!(shows(&h, "Tracing") && shows(&h, "Thickness"));
    // The drop-down just right of its "Tracing" label: Ray Traced.
    let at_tracing = in_inspector(&h, "Tracing") + vec2(110.0, 0.0);
    click(&mut h, at_tracing);
    let q = at(&h, "Ray Traced");
    click(&mut h, q);
    frames(&mut h, 4);
    let saved = PostProfile::from_ron(&std::fs::read_to_string(&file).unwrap_or_default());
    assert!(saved.is_ok_and(|s| s.reflections.tracing == ReflectionTracing::RayTraced));
    assert!(!shows(&h, "Thickness"), "traced: no march");
    let _ = std::fs::remove_dir_all(dir);
}

/// The Tag drop-down tags the entity.
#[test]
fn entities_are_tagged_from_the_inspector() {
    let (mut h, dir) = editor("tag");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    // The drop-down just right of its "Tag" label.
    let p = in_inspector(&h, "Tag") + vec2(110.0, 0.0);
    click(&mut h, p);
    let q = at(&h, "Player");
    click(&mut h, q);
    assert_eq!(h.state().scene().tag(cube(&h)), "Player");
    ctrl(&mut h, Key::Z);
    assert_eq!(h.state().scene().tag(cube(&h)), "Untagged");
    let _ = std::fs::remove_dir_all(dir);
}

/// A number typed into a field applies without Enter: clicking elsewhere (another entity in
/// the Hierarchy, the Inspector showing it at once) keeps it; an expression typed key by key
/// (`+=10`) is worked out from the value the field had; Escape puts that value back.
#[test]
fn numbers_apply_when_the_field_is_left() {
    let (mut h, dir) = editor("number-leave");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let start = position(&h, "Cube").x;
    let p = field_of(&h, "Position");
    click(&mut h, p);
    keys(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "7");
    // Another entity: the Cube's fields aren't drawn any more.
    let row = in_hierarchy(&h, "Ground");
    click(&mut h, row);
    frames(&mut h, 2);
    assert_eq!(position(&h, "Cube").x, 7.0, "applied without Enter");

    // Into the Scene view (an empty corner of it).
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let p = field_of(&h, "Position");
    click(&mut h, p);
    keys(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "6");
    let view = h
        .state()
        .scene_view_rect()
        .unwrap_or_else(|| unreachable!("the Scene view shows"));
    click(&mut h, view.left_top() + vec2(30.0, 60.0));
    frames(&mut h, 2);
    assert_eq!(
        position(&h, "Cube").x,
        6.0,
        "applied clicking into the Scene view"
    );
    h.state_mut().select("Cube");
    frames(&mut h, 2);
    let p = field_of(&h, "Position");
    type_into(&mut h, p, "7");

    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let p = field_of(&h, "Position");
    click(&mut h, p);
    keys(&mut h, Modifiers::COMMAND, Key::A);
    for c in ["+", "=", "1", "0"] {
        type_text(&mut h, c);
    }
    let empty = in_inspector(&h, "Position") + vec2(0.0, 300.0);
    click(&mut h, empty);
    frames(&mut h, 2);
    assert_eq!(
        position(&h, "Cube").x,
        17.0,
        "7 + 10, not added up key by key"
    );

    let p = field_of(&h, "Position");
    click(&mut h, p);
    keys(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "123");
    press(&mut h, Key::Escape);
    frames(&mut h, 2);
    assert_eq!(position(&h, "Cube").x, 17.0, "Escape keeps what it was");
    let _ = start;
    let _ = std::fs::remove_dir_all(dir);
}

/// One angle of a rotation typed with several entities selected turns each by that angle
/// only: their other angles stay their own.
#[test]
fn one_angle_is_set_on_every_selected_rotation() {
    use glam::{EulerRot, Quat};
    let (mut h, dir) = editor("multi-rotation");
    let euler = |h: &H, name: &str| {
        let s = h.state().scene();
        let e = s.find(name).unwrap_or_else(|| unreachable!("{name}"));
        let (y, x, z) = s.transform(e).rotation.to_euler(EulerRot::YXZ);
        glam::Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI)
    };
    {
        let s = h.state_mut().scene_mut();
        for (name, y, z) in [("Cube", 45.0f32, 0.0f32), ("Ground", 0.0, 30.0)] {
            let e = s.find(name).unwrap_or_else(|| unreachable!("{name}"));
            let mut t = s.transform(e);
            t.rotation = Quat::from_euler(EulerRot::YXZ, y.to_radians(), 0.0, z.to_radians());
            s.set_transform(e, t);
        }
    }
    frames(&mut h, 2);
    assert!(h.state_mut().select("Cube"));
    assert!(h.state_mut().select_also("Ground"));
    frames(&mut h, 2);
    let p = field_of(&h, "Rotation");
    type_into(&mut h, p, "10");
    for (name, want) in [
        ("Cube", glam::Vec3::new(10.0, 45.0, 0.0)),
        ("Ground", glam::Vec3::new(10.0, 0.0, 30.0)),
    ] {
        let got = euler(&h, name);
        assert!(got.abs_diff_eq(want, 0.01), "{name}: {got} (wanted {want})");
    }
    let _ = std::fs::remove_dir_all(dir);
}
