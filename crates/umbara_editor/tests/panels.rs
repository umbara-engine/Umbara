//! More panels driven as a person would: the Animator's graph, the terrain's layers and
//! paint, the PKG Manager (a tab from the start), the Occlusion Culling tab and the
//! Navigation tab. (Nothing
//! here plays the game: stopping forgets every terrain's unsaved strokes, and tests run side
//! by side.)

mod common;

use common::*;
use egui::{Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;

/// The Animator tab: a state made from the canvas's menu is saved in the controller; Delete
/// takes it away again.
#[test]
fn animator_states_are_made_and_deleted() {
    let (mut h, dir) = editor("animator-states");
    assert!(h.state_mut().select("Cube"));
    h.state_mut().open_animator_tab();
    frames(&mut h, 3);
    click_label(&mut h, "Create Animator Controller");
    frames(&mut h, 3);
    let file = root(&dir).join("Assets/Animations/Cube.uanimator");
    let states = |p: &std::path::Path| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| umbara_scene::animator::AnimatorController::from_ron(&t).ok())
            .map_or(0, |c| c.states.len())
    };
    let before = states(&file);
    // The canvas: the middle of the centre panel.
    let canvas = point(690.0, 420.0);
    right_click(&mut h, canvas);
    let p = at(&h, "Create State");
    click(&mut h, p);
    frames(&mut h, 3);
    assert_eq!(states(&file), before + 1, "made and saved");
    // It's selected: Delete, over the canvas.
    h.event(egui::Event::PointerMoved(canvas));
    press(&mut h, Key::Delete);
    frames(&mut h, 3);
    assert_eq!(states(&file), before, "deleted");
    let _ = std::fs::remove_dir_all(dir);
}

/// A terrain's layers: Add Layer gives it a second; Paint with it, dragged over the ground,
/// changes the shares there; the trash removes the layer.
#[test]
fn terrain_layers_are_added_painted_and_removed() {
    use umbara_scene::terrain::TerrainSet;
    let (mut h, dir) = editor("terrain-layers");
    h.state_mut().create_entity(umbara_editor::Create::Terrain);
    frames(&mut h, 4);
    let layers = |h: &H| {
        let set = TerrainSet::of(h.state().scene());
        set.tiles
            .first()
            .and_then(|t| t.data.read().ok().map(|d| d.layers.len()))
            .unwrap_or(0)
    };
    assert_eq!(layers(&h), 1);
    click_label(&mut h, "Add Layer");
    assert_eq!(layers(&h), 2, "added");
    click_label(&mut h, "Paint a layer's texture");
    // The second layer, picked in the Layer row.
    let second = at(&h, "■ Layer 2");
    click(&mut h, second);
    let (pivot, _) = h.state().scene_view_pivot();
    let c = on_screen(&h, pivot.with_y(0.0));
    drag_with(&mut h, c, c + vec2(4.0, 0.0), 30, Modifiers::NONE);
    frames(&mut h, 3);
    let share = TerrainSet::of(h.state().scene())
        .weights_at(pivot.x, pivot.z)
        .map_or(0.0, |w| w[1]);
    assert!(share > 0.2, "painted: {share}");
    click_label(&mut h, "Paint a layer's texture");
    let trash = at(&h, "Remove this layer");
    click(&mut h, trash);
    assert_eq!(layers(&h), 1, "removed");
    let _ = std::fs::remove_dir_all(dir);
}

/// The PKG Manager is a tab beside Game from the start (Scene still the one shown): chosen,
/// it lists the project's packages; its × closes it, and Window > PKG Manager brings it back.
#[test]
fn the_pkg_manager_tab_is_open_from_the_start() {
    let (mut h, dir) = editor("pkg-tab");
    assert_eq!(h.state().shown_tabs().0, "Scene");
    click_label(&mut h, "PKG Manager");
    assert_eq!(h.state().shown_tabs().0, "PKG Manager");
    assert!(shows(&h, "No packages imported into this project."));
    // Its toolbar: Import and Export (this one opens the Export Package window).
    assert!(shows(&h, "Import"), "the toolbar's Import");
    click_label(&mut h, "Export");
    assert!(shows(&h, "Export Package"), "the Export Package window");
    press(&mut h, egui::Key::Escape);
    frames(&mut h, 2);
    click_label(&mut h, "Close the PKG Manager tab");
    assert_eq!(h.state().shown_tabs().0, "Scene");
    assert!(!shows(&h, "PKG Manager"), "closed");
    menu(&mut h, &["Window", "PKG Manager"]);
    assert_eq!(h.state().shown_tabs().0, "PKG Manager", "back");
    let _ = std::fs::remove_dir_all(dir);
}

/// The PKG Manager lists an imported package; Forget takes it off the list, its files kept.
#[test]
fn packages_are_forgotten_in_the_pkg_manager() {
    let (mut h, dir) = editor("pkg-forget");
    let other = dir.join("Other/Assets");
    let mat = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    let _ = umbara_assets::write_new_asset(&other.join("Moss.umat"), mat);
    let file = dir.join("Moss.umbarapkg");
    let manifest = umbara_assets::package::Manifest {
        name: "Moss".into(),
        version: "1.0.0".into(),
        ..Default::default()
    };
    let r =
        umbara_assets::package::export(&other, &["Moss.umat".to_owned()], &manifest, None, &file);
    assert!(r.is_ok(), "{r:?}");
    let project = root(&dir);
    h.state_mut().open_package(&file, &project);
    frames(&mut h, 3);
    click_label(&mut h, "Import");
    frames(&mut h, 3);
    assert!(shows(&h, "Version 1.0.0"), "listed");
    click_label(&mut h, "Forget");
    frames(&mut h, 4);
    assert!(
        shows(&h, "No packages imported into this project."),
        "forgotten"
    );
    assert!(project.join("Assets/Moss.umat").is_file(), "its file stays");
    let _ = std::fs::remove_dir_all(dir);
}

/// Window > Occlusion Culling: its cell size is typed in (undoably); without a GPU, Bake
/// says it needs one and writes nothing.
#[test]
fn occlusion_settings_are_edited_and_baking_needs_a_gpu() {
    let (mut h, dir) = editor("occlusion");
    assert_eq!(h.state().occlusion_preview_state(), (false, None));
    menu(&mut h, &["Window", "Occlusion Culling"]);
    // Open, it previews at once: as the Scene view's camera, or as the camera selected.
    assert_eq!(h.state().occlusion_preview_state(), (true, None));
    click_label(&mut h, "Main Camera");
    assert_eq!(
        h.state().occlusion_preview_state(),
        (true, Some("Main Camera".to_owned()))
    );
    menu(&mut h, &["Window", "Occlusion Culling"]);
    let row = at(&h, "Cell Size");
    let r = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    click(&mut h, egui::pos2(r.left() + r.width() * 0.6, row.y));
    keys(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "4");
    press(&mut h, Key::Enter);
    assert_eq!(h.state().scene().settings.occlusion.cell_size, 4.0);
    h.event(egui::Event::PointerMoved(point(100.0, 400.0)));
    ctrl(&mut h, Key::Z);
    assert_eq!(
        h.state().scene().settings.occlusion.cell_size,
        8.0,
        "undone"
    );
    // Static: what's culled and what hides it.
    for name in ["Cube", "Ground"] {
        let s = h.state_mut().scene_mut();
        if let Some(e) = s.find(name) {
            s.set_statics(e, umbara_scene::components::StaticFlags::ALL);
        }
    }
    frames(&mut h, 2);
    // The Bake button (under the section of the same name).
    let bake = h
        .query_all_by_label("Bake")
        .map(|n| n.rect().center())
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!());
    click(&mut h, bake);
    frames(&mut h, 3);
    let errors = h.state().console_errors();
    assert!(errors.iter().any(|e| e.contains("GPU")), "{errors:?}");
    assert!(
        !root(&dir)
            .join("Assets/Scenes/Main Occlusion.uocc")
            .exists()
    );
    assert!(h.state().scene_occlusion().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// The Navigation tab: a setting edited, the ground baked into a navmesh beside the scene
/// (the scene pointed at it, undone and redone), then cleared.
#[test]
fn the_navmesh_is_baked_undone_and_cleared() {
    let (mut h, dir) = editor("navigation");
    menu(&mut h, &["Window", "Navigation"]);
    frames(&mut h, 2);
    assert!(
        h.query_by_label("Not yet: agents have nowhere to walk")
            .is_some()
    );
    let row = at(&h, "Radius");
    let r = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    click(&mut h, egui::pos2(r.left() + r.width() * 0.6, row.y));
    keys(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "0.5");
    press(&mut h, Key::Enter);
    assert_eq!(h.state().scene().settings.navigation.agent_radius, 0.5);
    let bake = h
        .query_all_by_label("Bake")
        .map(|n| n.rect().center())
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!());
    click(&mut h, bake);
    frames(&mut h, 3);
    let file = root(&dir).join("Assets/Scenes/Main NavMesh.unav");
    assert!(file.exists(), "{:?}", h.state().console_errors());
    let mesh = h
        .state_mut()
        .scene_navmesh()
        .unwrap_or_else(|| unreachable!());
    assert!(mesh.poly_count() > 0);
    // The ground is a 10 m plane: walked up to half a metre from its rim.
    let near = mesh.nearest(glam::Vec3::new(4.9, 0.0, 0.0), glam::Vec3::splat(1.0));
    let near = near.unwrap_or_else(|| unreachable!()).1;
    assert!((near.x - 4.5).abs() < 0.15, "{near}");
    assert!(h.query_by_label_contains("polygons)").is_some());
    h.event(egui::Event::PointerMoved(point(100.0, 400.0)));
    ctrl(&mut h, Key::Z);
    assert!(
        h.state().scene().settings.navigation.data.is_none(),
        "undone"
    );
    ctrl(&mut h, Key::Y);
    assert!(
        !h.state().scene().settings.navigation.data.is_none(),
        "redone"
    );
    let clear = h
        .query_all_by_label("Clear")
        .map(|n| n.rect().center())
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!());
    click(&mut h, clear);
    frames(&mut h, 2);
    assert!(h.state().scene().settings.navigation.data.is_none());
    assert!(h.state_mut().scene_navmesh().is_none());
    let _ = std::fs::remove_dir_all(dir);
}
