//! The Scene view driven with the mouse: picking, the gizmos, the selection rectangle, the
//! camera, terrain brushes and spline points. No GPU: picking falls back to rays against the
//! meshes, and the gizmos and overlays still draw.

mod common;

use common::*;
use egui::{Key, Modifiers, vec2};
use glam::Vec3;

/// The screen direction a world axis takes from `p`, made `len` points long.
fn along(h: &H, p: Vec3, axis: Vec3, len: f32) -> egui::Vec2 {
    let a = on_screen(h, p);
    let b = on_screen(h, p + axis * 0.05);
    (b - a).normalized() * len
}

/// A click on the Cube selects it, Shift+click adds the Ground, Ctrl+click takes it away
/// again, and a click on the sky selects nothing.
#[test]
fn clicks_in_the_scene_view_select() {
    let (mut h, dir) = editor("pick");
    press(&mut h, Key::Escape);
    let cube = on_screen(&h, position(&h, "Cube"));
    click(&mut h, cube);
    assert_eq!(selected(&h).as_deref(), Some("Cube"));
    let ground = on_screen(&h, position(&h, "Ground") + Vec3::new(3.0, 0.0, 3.0));
    click_with(&mut h, ground, Modifiers::SHIFT);
    let mut names = h.state().selected_names();
    names.sort();
    assert_eq!(names, ["Cube", "Ground"]);
    click_with(&mut h, ground, Modifiers::COMMAND);
    assert_eq!(h.state().selected_names(), ["Cube"]);
    // High in the view's left: sky.
    let sky = point(400.0, 180.0);
    click(&mut h, sky);
    assert!(h.state().selected_names().is_empty(), "nothing there");
    let _ = std::fs::remove_dir_all(dir);
}

/// The Move tool's x arrow drags the Cube along x only; one undo puts it back.
#[test]
fn the_move_gizmo_drags_along_its_axis_and_undoes() {
    let (mut h, dir) = editor("move-gizmo");
    assert!(h.state_mut().select("Cube"));
    press(&mut h, Key::W);
    let start = position(&h, "Cube");
    let c = on_screen(&h, start);
    let d = along(&h, start, Vec3::X, 45.0);
    drag(&mut h, c + d, c + d * 3.0);
    let now = position(&h, "Cube");
    assert!(now.x > start.x + 0.1, "moved along x: {start} → {now}");
    assert!((now.y - start.y).abs() < 1e-4 && (now.z - start.z).abs() < 1e-4);
    ctrl(&mut h, Key::Z);
    assert_eq!(position(&h, "Cube"), start);
    let _ = std::fs::remove_dir_all(dir);
}

/// The Scale tool's y handle stretches the Cube along y only.
#[test]
fn the_scale_gizmo_stretches_along_its_axis() {
    let (mut h, dir) = editor("scale-gizmo");
    assert!(h.state_mut().select("Cube"));
    press(&mut h, Key::R);
    let p = position(&h, "Cube");
    let c = on_screen(&h, p);
    let d = along(&h, p, Vec3::Y, 45.0);
    drag(&mut h, c + d, c + d * 2.5);
    let s = {
        let sc = h.state().scene();
        sc.find("Cube").map(|e| sc.transform(e).scale)
    };
    let Some(s) = s else { unreachable!() };
    assert!(s.y > 1.2, "taller: {s}");
    assert!((s.x - 1.0).abs() < 1e-4 && (s.z - 1.0).abs() < 1e-4, "{s}");
    let _ = std::fs::remove_dir_all(dir);
}

/// The Rotate tool's rings turn the Cube about one axis.
#[test]
fn the_rotate_gizmo_turns_about_its_axis() {
    let (mut h, dir) = editor("rotate-gizmo");
    assert!(h.state_mut().select("Cube"));
    press(&mut h, Key::E);
    let p = position(&h, "Cube");
    // A point on the y ring (about y: the ring lies flat), a little in front.
    let c = on_screen(&h, p);
    let front = on_screen(&h, p + Vec3::new(0.0, 0.0, 0.05));
    let toward = (front - c).normalized();
    // Find the ring on screen: the rotate gizmo's rings are as wide as its arrows (90
    // points at the default handle size, 1.35), so start near there.
    let grab = c + toward * 70.0 * 1.35;
    let side = vec2(-toward.y, toward.x) * 60.0;
    drag(&mut h, grab, grab + side);
    let r = {
        let sc = h.state().scene();
        sc.find("Cube").map(|e| sc.transform(e).rotation)
    };
    let Some(r) = r else { unreachable!() };
    let (axis, angle) = r.to_axis_angle();
    assert!(angle.abs() > 0.05, "turned: {r}");
    assert!(axis.y.abs() > 0.99, "about y: {axis}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A rectangle dragged over empty space selects what it covers.
#[test]
fn a_rectangle_selects_what_it_covers() {
    let (mut h, dir) = editor("marquee");
    press(&mut h, Key::Escape);
    let cube = on_screen(&h, position(&h, "Cube"));
    // From above and left of the Cube (sky) to below and right of it.
    let from = cube + vec2(-60.0, -120.0);
    let to = cube + vec2(60.0, 40.0);
    drag(&mut h, from, to);
    assert!(
        h.state().selected_names().contains(&"Cube".to_owned()),
        "{:?}",
        h.state().selected_names()
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// F frames the selection: the camera looks at it, close.
#[test]
fn frame_selected_looks_at_the_selection() {
    let (mut h, dir) = editor("frame");
    let far = Vec3::new(40.0, 3.0, -25.0);
    {
        let s = h.state_mut().scene_mut();
        let e = s.spawn("Far", None);
        s.set_transform(e, umbara_scene::components::Transform::from_position(far));
    }
    assert!(h.state_mut().select("Far"));
    frames(&mut h, 2);
    // Over the view, so the key goes to it.
    let c = on_screen(&h, position(&h, "Cube"));
    h.event(egui::Event::PointerMoved(c));
    press(&mut h, Key::F);
    frames(&mut h, 30);
    let (pivot, _) = h.state().scene_view_pivot();
    assert!(pivot.distance(far) < 0.5, "looking at it: {pivot}");
    let _ = std::fs::remove_dir_all(dir);
}

/// 2 switches the view to 2D (looking straight ahead, flat) and back to where it was.
#[test]
fn the_2d_mode_comes_and_goes() {
    let (mut h, dir) = editor("2d");
    let before = h.state().scene_view_pivot();
    let c = on_screen(&h, position(&h, "Cube"));
    h.event(egui::Event::PointerMoved(c));
    press(&mut h, Key::Num2);
    assert!(h.state().scene_view_is_2d());
    press(&mut h, Key::Num2);
    assert!(!h.state().scene_view_is_2d());
    assert_eq!(h.state().scene_view_pivot(), before);
    let _ = std::fs::remove_dir_all(dir);
}

/// A locked entity (L) isn't picked by a click: what's behind it is.
#[test]
fn locked_entities_are_not_picked() {
    let (mut h, dir) = editor("locked");
    assert!(h.state_mut().select("Cube"));
    let c = on_screen(&h, position(&h, "Cube"));
    h.event(egui::Event::PointerMoved(c));
    press(&mut h, Key::L);
    press(&mut h, Key::Escape);
    click(&mut h, c);
    assert_ne!(selected(&h).as_deref(), Some("Cube"));
    let _ = std::fs::remove_dir_all(dir);
}

/// The wheel moves the camera closer.
#[test]
fn the_wheel_zooms() {
    let (mut h, dir) = editor("zoom");
    let (_, before) = h.state().scene_view_pivot();
    let c = on_screen(&h, position(&h, "Cube"));
    h.event(egui::Event::PointerMoved(c));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 3.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    frames(&mut h, 3);
    let (_, after) = h.state().scene_view_pivot();
    assert!(after < before, "closer: {before} → {after}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Entity > 3D Object > Terrain makes a terrain with its data; Raise, dragged over it,
/// lifts the ground; the stroke is saved when let go, and undo takes it back.
#[test]
fn terrains_are_made_painted_saved_and_undone() {
    use umbara_scene::terrain::TerrainSet;
    let (mut h, dir) = editor("terrain");
    menu(&mut h, &["Entity", "World", "Terrain"]);
    frames(&mut h, 3);
    let file = root(&dir).join("Assets/Terrains/Terrain.uterrain");
    assert!(file.is_file(), "its data");
    assert_eq!(selected(&h).as_deref(), Some("Terrain"));
    // Its ground at the view's middle.
    let (pivot, _) = h.state().scene_view_pivot();
    let height = |h: &H| TerrainSet::of(h.state().scene()).height_at(pivot.x, pivot.z);
    assert_eq!(height(&h), Some(0.0));
    click_label(&mut h, "Raise the ground (Shift: lower it)");
    let c = on_screen(&h, pivot);
    drag_with(&mut h, c, c + vec2(4.0, 0.0), 30, Modifiers::NONE);
    frames(&mut h, 3);
    let raised = height(&h).unwrap_or_default();
    assert!(raised > 0.05, "raised: {raised}");
    let saved = std::fs::read(&file)
        .ok()
        .and_then(|b| umbara_scene::terrain::TerrainData::from_bytes(&b).ok());
    assert!(
        saved.is_some_and(|d| d.heights.iter().any(|&v| v > 0.05)),
        "written"
    );
    // Clicks paint, they don't select (the Cube is under the pointer too).
    assert_eq!(selected(&h).as_deref(), Some("Terrain"));
    ctrl(&mut h, Key::Z);
    frames(&mut h, 3);
    assert_eq!(height(&h), Some(0.0), "undone");
    // The tool off again: clicks select.
    click_label(&mut h, "Raise the ground (Shift: lower it)");
    let _ = std::fs::remove_dir_all(dir);
}

/// A terrain's East button adds the terrain beside it, its edge carrying on, and selects it.
#[test]
fn terrain_neighbours_are_added_from_the_inspector() {
    use umbara_scene::components::Terrain;
    let (mut h, dir) = editor("terrain-neighbour");
    h.state_mut().create_entity(umbara_editor::Create::Terrain);
    frames(&mut h, 4);
    click_label(&mut h, "East");
    frames(&mut h, 3);
    let s = h.state().scene();
    let terrains: Vec<String> = s
        .walk()
        .into_iter()
        .filter(|&e| s.has::<Terrain>(e))
        .map(|e| s.name(e))
        .collect();
    assert_eq!(terrains.len(), 2, "{terrains:?}");
    let new = selected(&h).unwrap_or_default();
    assert!(new.starts_with("Terrain "), "{new}");
    let east = position(&h, &new);
    let west = position(&h, "Terrain");
    assert!((east.x - west.x - 128.0).abs() < 1e-3, "{west} {east}");
    // Its own data.
    let files = std::fs::read_dir(root(&dir).join("Assets/Terrains"))
        .map(|d| {
            d.flatten()
                .filter(|f| f.path().extension().is_some_and(|x| x == "uterrain"))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(files, 2);
    ctrl(&mut h, Key::Z);
    assert!(h.state().scene().find(&new).is_none(), "undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// A spline's point dragged moves along the ground; Ctrl+drag adds a point after it.
#[test]
fn spline_points_are_dragged_and_added() {
    use umbara_scene::spline::Spline;
    let (mut h, dir) = editor("spline-points");
    h.state_mut().create_entity(umbara_editor::Create::Spline);
    frames(&mut h, 3);
    let spline = |h: &H| {
        let s = h.state().scene();
        s.find("Spline").and_then(|e| {
            let m = s.global_matrix(e);
            s.get::<Spline>(e).map(|sp| {
                sp.points
                    .iter()
                    .map(|p| m.transform_point3(p.position))
                    .collect::<Vec<Vec3>>()
            })
        })
    };
    let Some(before) = spline(&h) else {
        unreachable!("made")
    };
    let p = on_screen(&h, before[0]);
    drag(&mut h, p, p + vec2(40.0, 0.0));
    let Some(after) = spline(&h) else {
        unreachable!()
    };
    assert!(after[0].distance(before[0]) > 0.05, "moved");
    assert!((after[0].y - before[0].y).abs() < 1e-3, "along the ground");
    let p = on_screen(&h, after[1]);
    drag_with(&mut h, p, p + vec2(0.0, 30.0), 8, Modifiers::COMMAND);
    let Some(more) = spline(&h) else {
        unreachable!()
    };
    assert_eq!(more.len(), after.len() + 1, "a point added");
    let _ = std::fs::remove_dir_all(dir);
}
