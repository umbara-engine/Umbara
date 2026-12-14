//! The editor driven as a person would, through its shortcuts, on a new project: what each
//! feature promises, checked on every build. No GPU needed (the views just draw nothing).

use std::path::PathBuf;

use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use umbara_editor::app::App;
use umbara_editor::project::Project;

/// A new project, open in an editor.
fn editor(tag: &str) -> (Harness<'static, App>, PathBuf) {
    let parent = std::env::temp_dir().join(format!("umbara-editor-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    let _ = std::fs::create_dir_all(&parent);
    let project = Project::create(&parent, "Test");
    let Ok(project) = project else {
        unreachable!("{:?}", project.err());
    };
    let mut h = Harness::builder()
        .with_size([1600.0, 940.0])
        .build_eframe(|cc| App::new(cc));
    h.state_mut().open_project(&project.root);
    frames(&mut h, 3);
    (h, parent)
}

fn frames(h: &mut Harness<'static, App>, n: usize) {
    for _ in 0..n {
        h.step();
    }
}

fn ctrl(h: &mut Harness<'static, App>, key: Key) {
    h.key_press_modifiers(Modifiers::COMMAND, key);
    frames(h, 2);
}

fn press(h: &mut Harness<'static, App>, key: Key) {
    h.key_press(key);
    frames(h, 2);
}

/// A model's own material extracted to a material asset beside it: the renderers using it
/// switch to the copy, in one undoable step.
#[test]
fn model_materials_are_extracted_to_assets() {
    use umbara_scene::components::{MaterialRef, MeshRenderer};
    let (mut h, dir) = editor("extract");
    let model = dir.join("Test/Assets/tri.gltf");
    let _ = std::fs::write(&model, TRIANGLE_GLTF);
    let Some(guid) = h.state_mut().import(&model) else {
        unreachable!("the model is found");
    };
    let r = format!("{guid}#mat0");
    let Some(cube) = h.state().scene().find("Cube") else {
        unreachable!("the default scene has a cube");
    };
    let Some(mut mr) = h.state().scene().get::<MeshRenderer>(cube) else {
        unreachable!("with a renderer");
    };
    mr.material = MaterialRef::new(&r);
    h.state_mut().scene_mut().insert(cube, mr);
    frames(&mut h, 2);
    h.state_mut().extract_material(&r);
    frames(&mut h, 2);
    let file = dir.join("Test/Assets/tri Triangle.umat");
    assert!(file.is_file(), "written beside the model");
    let Some(new) = h.state_mut().import(&file) else {
        unreachable!("the material is an asset");
    };
    let material = |h: &Harness<'static, App>| {
        h.state()
            .scene()
            .get::<MeshRenderer>(cube)
            .map(|m| m.material.0)
            .unwrap_or_default()
    };
    assert_eq!(material(&h), new);
    assert_eq!(last_label(&h).as_deref(), Some("Extract Material"));
    ctrl(&mut h, Key::Z);
    assert_eq!(material(&h), r, "undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// A model placed in the scene is an instance of it: edited, its file reaches the instance
/// (keeping what the scene changed), and nothing is applied back to the file.
#[test]
fn placed_models_follow_their_file() {
    use umbara_scene::components::PrefabLink;
    let (mut h, dir) = editor("model-instance");
    let model = dir.join("Test/Assets/tri.gltf");
    let _ = std::fs::write(&model, TRIANGLE_GLTF);
    assert!(h.state_mut().import(&model).is_some());
    h.state_mut().add_asset(&model);
    frames(&mut h, 2);
    let scene = h.state().scene();
    let (Some(root), Some(tri)) = (scene.find("tri"), scene.find("Tri")) else {
        unreachable!("placed");
    };
    assert!(scene.get::<PrefabLink>(root).is_some_and(|l| l.root));
    // Changed in the scene: the mesh's entity switched off.
    assert!(h.state_mut().select("Tri"));
    frames(&mut h, 2);
    h.state_mut().scene_mut().set_active(tri, false);
    frames(&mut h, 40);
    let link = h.state().scene().get::<PrefabLink>(tri);
    assert_eq!(link.map(|l| l.overrides), Some(vec!["active".to_owned()]));
    // The file edited: a second node beside the first.
    let edited = TRIANGLE_GLTF
        .replace(r#""nodes": [0]"#, r#""nodes": [0, 1]"#)
        .replace(
            r#""mesh": 0}]"#,
            r#""mesh": 0}, {"name": "Tri2", "mesh": 0}]"#,
        );
    assert_ne!(edited, TRIANGLE_GLTF);
    std::thread::sleep(std::time::Duration::from_millis(20));
    let _ = std::fs::write(&model, &edited);
    h.state_mut().refresh();
    frames(&mut h, 2);
    let scene = h.state().scene();
    assert!(scene.find("Tri2").is_some(), "the file's new node came in");
    assert!(!scene.is_active(tri), "what the scene changed is kept");
    // Apply All doesn't write the scene into the model's file.
    h.state_mut().apply_instance("tri");
    frames(&mut h, 2);
    assert_eq!(std::fs::read_to_string(&model).unwrap_or_default(), edited);
    let _ = std::fs::remove_dir_all(dir);
}

/// A material dropped on an entity becomes its renderer's material, in one undoable step.
#[test]
fn materials_dropped_on_entities_are_theirs() {
    use umbara_scene::components::MeshRenderer;
    let (mut h, dir) = editor("drop-material");
    let path = dir.join("Test/Assets/Red.umat");
    let text = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    let _ = std::fs::write(&path, text);
    let Some(guid) = h.state_mut().import(&path) else {
        unreachable!("the material is an asset");
    };
    frames(&mut h, 2);
    h.state_mut().drop_asset_on(&path, "Cube");
    frames(&mut h, 2);
    let material = |h: &Harness<'static, App>| {
        let s = h.state().scene();
        s.find("Cube")
            .and_then(|c| s.get::<MeshRenderer>(c))
            .map(|m| m.material.0)
            .unwrap_or_default()
    };
    assert_eq!(material(&h), guid);
    assert_eq!(last_label(&h).as_deref(), Some("Assign Material"));
    ctrl(&mut h, Key::Z);
    assert_ne!(material(&h), guid, "undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// A material dropped on a prefab instance is an override even when the selection has moved
/// on by the time the edit ends, so it's still there when the scene is opened again.
#[test]
fn materials_dropped_on_instances_stay_after_reopening() {
    use umbara_scene::components::{MeshRenderer, PrefabLink};
    let (mut h, dir) = editor("instance-material");
    let Some(prefab) = h.state_mut().make_prefab("Cube") else {
        unreachable!("the cube becomes a prefab");
    };
    frames(&mut h, 2);
    h.state_mut().add_asset(&prefab);
    frames(&mut h, 2);
    let path = dir.join("Test/Assets/Red.umat");
    let text = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    let _ = std::fs::write(&path, text);
    let Some(guid) = h.state_mut().import(&path) else {
        unreachable!("the material is an asset");
    };
    frames(&mut h, 2);
    let all = {
        let s = h.state().scene();
        let g = s
            .find("Cube")
            .and_then(|c| s.get::<PrefabLink>(c))
            .map(|l| l.prefab.0)
            .unwrap_or_default();
        umbara_scene::prefab::instances(s, &g)
    };
    assert_eq!(all.len(), 2);
    let (first, second) = (all[0], all[1]);
    h.state_mut().scene_mut().set_name(second, "Wheel");
    frames(&mut h, 2);
    // Dropped on the second, then the first selected before the edit ends.
    h.state_mut().drop_asset_on(&path, "Wheel");
    h.state_mut().selection_set(first);
    frames(&mut h, 3);
    let overrides = h
        .state()
        .scene()
        .get::<PrefabLink>(second)
        .map(|l| l.overrides)
        .unwrap_or_default();
    assert!(
        overrides.iter().any(|o| o == "Mesh Renderer.material"),
        "{overrides:?}"
    );
    // Saved, and opened again: the material is still the one dropped.
    ctrl(&mut h, Key::S);
    let root = h.state().project_root().unwrap_or_default();
    h.state_mut().open_project(&root);
    frames(&mut h, 3);
    let s = h.state().scene();
    let material = s
        .find("Wheel")
        .and_then(|w| s.get::<MeshRenderer>(w))
        .map(|m| m.material.0);
    assert_eq!(material.as_deref(), Some(guid.as_str()));
    let _ = std::fs::remove_dir_all(dir);
}

/// A package made with a newer editor is shown with a warning, before importing it and in
/// the PKG Manager tab after.
#[test]
fn packages_from_newer_editors_warn() {
    let (mut h, dir) = editor("package-newer");
    let other = dir.join("Other/Assets");
    let mat = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    let r = umbara_assets::write_new_asset(&other.join("Materials/Fern.umat"), mat);
    assert!(r.is_ok(), "{r:?}");
    let file = dir.join("Fern.umbarapkg");
    let manifest = umbara_assets::package::Manifest {
        name: "Fern".into(),
        version: "1.0.0".into(),
        made_with: "99.0.0".into(),
        ..Default::default()
    };
    let r = umbara_assets::package::export(
        &other,
        &["Materials/Fern.umat".to_owned()],
        &manifest,
        None,
        &file,
    );
    assert!(r.is_ok(), "{r:?}");
    let root = h.state().project_root().unwrap_or_default();
    h.state_mut().open_package(&file, &root);
    frames(&mut h, 3);
    let warning = format!(
        "Made with Umbara 99.0.0, newer than this editor ({})",
        env!("CARGO_PKG_VERSION")
    );
    assert!(h.query_by_label(&warning).is_some(), "before importing");
    h.get_by_label("Import").click();
    frames(&mut h, 4);
    assert!(
        h.query_by_label(&warning).is_some(),
        "in the PKG Manager tab"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A package made from another project's material is shown, imported with its GUID, and
/// listed in the PKG Manager tab.
#[test]
fn packages_are_imported_and_listed() {
    let (mut h, dir) = editor("package");
    let other = dir.join("Other/Assets");
    let mat = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    let Ok(guid) = umbara_assets::write_new_asset(&other.join("Materials/Moss.umat"), mat) else {
        unreachable!()
    };
    let file = dir.join("Moss.umbarapkg");
    let manifest = umbara_assets::package::Manifest {
        name: "Moss".into(),
        author: "Tester".into(),
        version: "2.1.0".into(),
        description: "A green material".into(),
        ..Default::default()
    };
    let r = umbara_assets::package::export(
        &other,
        &["Materials/Moss.umat".to_owned()],
        &manifest,
        None,
        &file,
    );
    assert!(r.is_ok(), "{r:?}");
    let root = h.state().project_root().unwrap_or_default();
    h.state_mut().open_package(&file, &root);
    frames(&mut h, 3);
    h.get_by_label("Import").click();
    frames(&mut h, 4);
    let placed = root.join("Assets/Materials/Moss.umat");
    assert!(placed.is_file());
    let (db, _) = umbara_assets::AssetDb::open(&root.join("Assets"));
    assert_eq!(db.guid(&placed), Some(guid.as_str()));
    // The PKG Manager tab, open beside Game, shows it.
    assert!(h.query_by_label("Version 2.1.0").is_some());
    assert!(h.query_by_label("By Tester").is_some());
    // An old package says nothing of its editor: no line, no warning.
    assert!(h.query_by_label_contains("Made with Umbara").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// A whole game's package (made with the project's settings) imported into a new project:
/// its scene and settings replace the new project's (their conflicts start ticked), the open
/// scene shows the game's, and the project takes its tags and layer names.
#[test]
fn whole_games_take_a_new_project() {
    let (mut h, dir) = editor("game-package");
    let game = Project::create(&dir, "Game");
    let Ok(mut game) = game else {
        unreachable!("{:?}", game.err())
    };
    let mut scene = umbara_scene::Scene::default_3d("Main");
    scene.spawn("Hole 1", None);
    let main = game.root.join("Assets/Scenes/Main.uscene");
    let _ = std::fs::write(&main, scene.to_ron().unwrap_or_default());
    game.tags_and_layers.tags.push("Ball".into());
    game.tags_and_layers.layers[8] = "Ball".into();
    let (db, _) = umbara_assets::AssetDb::open(&game.assets());
    assert!(game.ensure_settings(&db).is_ok());
    let (db, _) = umbara_assets::AssetDb::open(&game.assets());
    let scene_guid = db.guid(&main).map(str::to_owned).unwrap_or_default();
    assert!(!scene_guid.is_empty());
    game.build.scenes = vec![scene_guid.clone()];
    let files = umbara_assets::package::expand(&game.assets(), &[game.assets()]);
    let manifest = umbara_assets::package::Manifest {
        name: "Game".into(),
        version: "1.0.0".into(),
        project: Some(game.package_settings()),
        ..Default::default()
    };
    let file = dir.join("Game.umbarapkg");
    let r = umbara_assets::package::export(&game.assets(), &files, &manifest, None, &file);
    assert!(r.is_ok(), "{r:?}");

    let root = h.state().project_root().unwrap_or_default();
    assert!(
        h.state().scene().find("Hole 1").is_none(),
        "the new project's scene"
    );
    h.state_mut().open_package(&file, &root);
    frames(&mut h, 3);
    assert!(h.query_by_label("Project settings").is_some(), "offered");
    assert!(
        h.query_all_by_label("Conflict").count() >= 2,
        "{}",
        "its scene and settings"
    );
    h.get_by_label("Import").click();
    frames(&mut h, 4);
    assert!(
        h.state().scene().find("Hole 1").is_some(),
        "the game's scene, open"
    );
    let (db, _) = umbara_assets::AssetDb::open(&root.join("Assets"));
    assert_eq!(
        db.guid(&root.join("Assets/Scenes/Main.uscene")),
        Some(scene_guid.as_str())
    );
    let Ok(taken) = Project::open(&root) else {
        unreachable!("the project")
    };
    assert_eq!(taken.tags_and_layers.layers[8], "Ball");
    assert!(taken.tags_and_layers.tags.contains(&"Ball".to_owned()));
    assert_eq!(taken.build.scenes, [scene_guid]);
    assert_eq!(taken.settings.physics, game.settings.physics);
    // Not a new project any more: another game's conflicts would start unticked.
    assert!(!taken.is_untouched());
    let _ = std::fs::remove_dir_all(dir);
}

/// A package of settings without a scene, imported into a new project: its post-processing
/// profile replaces the project's own, and the open scene's volume, which used that one, uses
/// the package's (the scene opened again as its file now is).
#[test]
fn replaced_assets_are_used_in_their_place() {
    use umbara_scene::components::Volume;
    let (mut h, dir) = editor("replaced-profile");
    let Ok(game) = Project::create(&dir, "Look") else {
        unreachable!("made")
    };
    let (db, _) = umbara_assets::AssetDb::open(&game.assets());
    let theirs = db
        .guid(&game.assets().join("Settings/Post Process.upost"))
        .map(str::to_owned)
        .unwrap_or_default();
    assert!(!theirs.is_empty());
    let files = ["Settings/Post Process.upost".to_owned()];
    let manifest = umbara_assets::package::Manifest {
        name: "Look".into(),
        ..Default::default()
    };
    let file = dir.join("Look.umbarapkg");
    let r = umbara_assets::package::export(&game.assets(), &files, &manifest, None, &file);
    assert!(r.is_ok(), "{r:?}");
    let profile = |h: &Harness<'static, App>| {
        let scene = h.state().scene();
        scene
            .find("Post Process Volume")
            .and_then(|v| scene.get::<Volume>(v))
            .map(|v| v.profile.0)
            .unwrap_or_default()
    };
    assert_ne!(profile(&h), theirs, "the new project's own");
    let root = h.state().project_root().unwrap_or_default();
    h.state_mut().open_package(&file, &root);
    frames(&mut h, 3);
    h.get_by_label("Import").click();
    frames(&mut h, 4);
    assert_eq!(profile(&h), theirs, "the package's, in its place");
    assert!(!h.state().has_unsaved_changes());
    let _ = std::fs::remove_dir_all(dir);
}

/// One triangle (glTF, its buffer inline).
const TRIANGLE_GLTF: &str = r#"{"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"name": "Tri", "translation": [1, 2, 3], "mesh": 0}], "meshes": [{"name": "Triangle", "primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "material": 0}]}], "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [1, 0.5, 0.25, 1]}}], "buffers": [{"byteLength": 44, "uri": "data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAAABAAIAAAA="}], "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}, {"buffer": 0, "byteOffset": 36, "byteLength": 6}], "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}, {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}]}"#;

#[test]
fn a_new_project_opens_its_main_scene() {
    let (h, dir) = editor("open");
    let app = h.state();
    assert_eq!(app.scene().name, "Main");
    assert!(app.scene().find("Main Camera").is_some());
    assert!(!app.has_unsaved_changes());
    assert!(!app.history().can_undo());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn delete_is_undone_and_redone() {
    let (mut h, dir) = editor("delete");
    let before = h.state().scene().to_data();
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);

    press(&mut h, Key::Delete);
    assert!(h.state().scene().find("Cube").is_none());
    assert!(h.state().has_unsaved_changes());
    let label = h
        .state()
        .history()
        .undo_actions()
        .last()
        .map(|a| a.label.clone());
    assert_eq!(label.as_deref(), Some("Delete Cube"));

    ctrl(&mut h, Key::Z);
    assert_eq!(
        h.state().scene().to_data(),
        before,
        "the cube is back as it was"
    );
    assert_eq!(h.state().selected_name().as_deref(), Some("Cube"));
    assert!(!h.state().has_unsaved_changes(), "back where it was saved");

    ctrl(&mut h, Key::Y);
    assert!(h.state().scene().find("Cube").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn duplicate_is_one_action() {
    let (mut h, dir) = editor("duplicate");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    ctrl(&mut h, Key::D);
    let cubes = |h: &Harness<'static, App>| {
        let s = h.state().scene();
        s.walk()
            .into_iter()
            .filter(|&e| s.name(e) == "Cube")
            .count()
    };
    assert_eq!(cubes(&h), 2);
    let labels: Vec<String> = h
        .state()
        .history()
        .undo_actions()
        .map(|a| a.label.clone())
        .collect();
    assert_eq!(labels, ["Duplicate Cube"]);
    ctrl(&mut h, Key::Z);
    assert_eq!(cubes(&h), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rename_in_the_hierarchy_is_undone() {
    let (mut h, dir) = editor("rename");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    press(&mut h, Key::F2);
    // The name is selected for typing over.
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text("Crate".to_owned()));
    frames(&mut h, 1);
    press(&mut h, Key::Enter);
    frames(&mut h, 2);
    assert!(h.state().scene().find("Crate").is_some(), "renamed");
    ctrl(&mut h, Key::Z);
    assert!(h.state().scene().find("Cube").is_some());
    assert!(h.state().scene().find("Crate").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// With the Hierarchy's focus, the arrow keys move the selection up and down its rows.
#[test]
fn the_arrow_keys_walk_the_hierarchy() {
    let (mut h, dir) = editor("arrows");
    h.get_by_label("Cube").click();
    frames(&mut h, 2);
    assert_eq!(h.state().selected_name().as_deref(), Some("Cube"));
    press(&mut h, Key::ArrowUp);
    let above = h.state().selected_name();
    assert!(
        above.is_some() && above.as_deref() != Some("Cube"),
        "{above:?}"
    );
    press(&mut h, Key::ArrowDown);
    assert_eq!(h.state().selected_name().as_deref(), Some("Cube"));
    let _ = std::fs::remove_dir_all(dir);
}

/// Holding an entity's row in the Hierarchy, then letting go, renames it.
#[test]
fn a_long_press_renames() {
    let (mut h, dir) = editor("longpress");
    let pos = h.get_by_label("Cube").rect().center();
    h.event(egui::Event::PointerMoved(pos));
    h.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    // Held still for longer than a long press.
    for _ in 0..50 {
        h.step();
    }
    h.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    frames(&mut h, 3);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text("Crate".to_owned()));
    frames(&mut h, 1);
    press(&mut h, Key::Enter);
    frames(&mut h, 2);
    assert!(h.state().scene().find("Crate").is_some(), "renamed");
    let _ = std::fs::remove_dir_all(dir);
}

/// Saving during Play writes the scene from before Play; an edit after Stop is still unsaved
/// (it used to take the number of Play's edit, which the save had noted).
#[test]
fn an_edit_after_saving_during_play_is_unsaved() {
    let (mut h, dir) = editor("playsave");
    // In the Inspector's name field (in Play, keys go to the game, not the Hierarchy).
    let rename = |h: &mut Harness<'static, App>, from: &str, to: &str| {
        assert!(h.state_mut().select(from));
        frames(h, 2);
        let field = h.get_all_by_value(from).last().map(|n| n.rect().center());
        let Some(at) = field else {
            unreachable!("a field with {from}")
        };
        click(h, at.x, at.y);
        frames(h, 1);
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.event(egui::Event::Text(to.to_owned()));
        frames(h, 1);
        press(h, Key::Enter);
        frames(h, 2);
        assert!(h.state().scene().find(to).is_some(), "renamed {to}");
    };
    ctrl(&mut h, Key::P);
    assert!(h.state().is_playing());
    frames(&mut h, 2);
    rename(&mut h, "Cube", "Played");
    ctrl(&mut h, Key::S);
    ctrl(&mut h, Key::P);
    assert!(!h.state().is_playing());
    assert!(!h.state().is_dirty(), "the scene as saved");
    rename(&mut h, "Cube", "Edited");
    assert!(h.state().is_dirty(), "an edit after Stop isn't saved");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn play_and_stop_leave_the_scene_and_the_history_alone() {
    let (mut h, dir) = editor("play");
    let before = h.state().scene().to_data();
    // The starter script on the cube, then play: it turns the cube.
    let script = dir.join("Test/Assets/Scripts/Rotator.luau");
    assert!(script.is_file());
    ctrl(&mut h, Key::P);
    assert!(h.state().is_playing());
    frames(&mut h, 10);
    ctrl(&mut h, Key::P);
    assert!(!h.state().is_playing());
    assert_eq!(h.state().scene().to_data(), before);
    assert!(!h.state().history().can_undo());
    assert!(!h.state().has_unsaved_changes());
    let _ = std::fs::remove_dir_all(dir);
}

fn ctrl_shift(h: &mut Harness<'static, App>, key: Key) {
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, key);
    frames(h, 2);
}

fn alt_shift(h: &mut Harness<'static, App>, key: Key) {
    h.key_press_modifiers(Modifiers::ALT | Modifiers::SHIFT, key);
    frames(h, 2);
}

fn count(h: &Harness<'static, App>, name: &str) -> usize {
    let s = h.state().scene();
    s.walk().into_iter().filter(|&e| s.name(e) == name).count()
}

fn last_label(h: &Harness<'static, App>) -> Option<String> {
    h.state()
        .history()
        .undo_actions()
        .last()
        .map(|a| a.label.clone())
}

#[test]
fn several_entities_are_deleted_and_come_back_together() {
    let (mut h, dir) = editor("multi");
    let before = h.state().scene().to_data();
    assert!(h.state_mut().select("Cube"));
    assert!(h.state_mut().select_also("Ground"));
    frames(&mut h, 1);
    press(&mut h, Key::Delete);
    assert_eq!(count(&h, "Cube") + count(&h, "Ground"), 0);
    assert_eq!(last_label(&h).as_deref(), Some("Delete 2 Entities"));
    ctrl(&mut h, Key::Z);
    assert_eq!(h.state().scene().to_data(), before);
    assert_eq!(h.state().selected_names(), ["Ground", "Cube"]);
    // Ctrl+A selects everything.
    ctrl(&mut h, Key::A);
    assert_eq!(h.state().selected_names().len(), 5);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn copy_and_paste_next_to_and_under_the_selection() {
    let (mut h, dir) = editor("paste");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    ctrl(&mut h, Key::C);
    ctrl(&mut h, Key::V);
    assert_eq!(count(&h, "Cube"), 2);
    assert_eq!(last_label(&h).as_deref(), Some("Paste Cube"));
    // The copy is selected, right after the original.
    let s = h.state().scene();
    let roots: Vec<String> = s.roots().iter().map(|&e| s.name(e)).collect();
    assert_eq!(
        roots,
        [
            "Main Camera",
            "Directional Light",
            "Post Process Volume",
            "Ground",
            "Cube",
            "Cube"
        ]
    );
    // As a child of the selected copy.
    ctrl_shift(&mut h, Key::V);
    let s = h.state().scene();
    let nested = s
        .walk()
        .into_iter()
        .filter(|&e| s.name(e) == "Cube" && s.parent(e).is_some())
        .count();
    assert_eq!(nested, 1);
    // Cut takes it away, undo brings it back.
    ctrl(&mut h, Key::X);
    assert_eq!(count(&h, "Cube"), 2);
    ctrl(&mut h, Key::Z);
    assert_eq!(count(&h, "Cube"), 3);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn empties_are_made_by_shortcut_at_the_top_or_as_children() {
    let (mut h, dir) = editor("empty");
    ctrl_shift(&mut h, Key::N);
    assert_eq!(h.state().selected_name().as_deref(), Some("Entity"));
    assert_eq!(last_label(&h).as_deref(), Some("Create Entity"));
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    alt_shift(&mut h, Key::N);
    let s = h.state().scene();
    let child = s
        .walk()
        .into_iter()
        .find(|&e| s.name(e) == "Entity" && s.parent(e).is_some());
    assert!(child.is_some_and(|c| s.parent(c).is_some_and(|p| s.name(p) == "Cube")));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn toggling_the_active_state_is_undoable() {
    let (mut h, dir) = editor("active");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    alt_shift(&mut h, Key::A);
    let active = |h: &Harness<'static, App>| {
        let s = h.state().scene();
        s.find("Cube").is_some_and(|e| s.is_active(e))
    };
    assert!(!active(&h));
    assert_eq!(last_label(&h).as_deref(), Some("Deactivate Cube"));
    ctrl(&mut h, Key::Z);
    assert!(active(&h));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn tool_keys_and_gizmo_toggles() {
    use umbara_editor::viewport::{PivotMode, Space, Tool};
    let (mut h, dir) = editor("tools");
    press(&mut h, Key::Y);
    assert_eq!(h.state().tool(), Tool::Transform);
    press(&mut h, Key::E);
    assert_eq!(h.state().tool(), Tool::Rotate);
    press(&mut h, Key::Z);
    press(&mut h, Key::X);
    let o = h.state().view_options();
    assert_eq!((o.pivot, o.space), (PivotMode::Center, Space::Local));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn hiding_and_isolating_in_the_scene_view() {
    let (mut h, dir) = editor("hide");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    press(&mut h, Key::H);
    assert!(h.state().is_hidden_in_scene_view("Cube"));
    press(&mut h, Key::H);
    assert!(!h.state().is_hidden_in_scene_view("Cube"));
    h.key_press_modifiers(Modifiers::SHIFT, Key::H);
    frames(&mut h, 2);
    assert!(h.state().is_hidden_in_scene_view("Ground"));
    assert!(!h.state().is_hidden_in_scene_view("Cube"));
    // Hiding is the editor's: nothing to undo, nothing unsaved.
    assert!(!h.state().has_unsaved_changes());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn step_starts_the_game_paused() {
    let (mut h, dir) = editor("step");
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::P);
    frames(&mut h, 2);
    assert!(h.state().is_playing());
    ctrl(&mut h, Key::P);
    assert!(!h.state().is_playing());
    let _ = std::fs::remove_dir_all(dir);
}

fn mesh_color(h: &Harness<'static, App>, e: umbara_scene::Entity) -> Option<[f32; 3]> {
    h.state()
        .scene()
        .get::<umbara_scene::components::MeshRenderer>(e)
        .map(|m| m.color.to_array())
}

#[test]
fn prefabs_are_made_placed_overridden_updated_and_applied() {
    use umbara_scene::components::{Color, MeshRenderer, PrefabLink};
    let (mut h, dir) = editor("prefab");
    let Some(file) = h.state_mut().make_prefab("Cube") else {
        unreachable!("the cube becomes a prefab");
    };
    assert!(file.ends_with("Assets/Cube.uprefab"));
    frames(&mut h, 2);
    assert_eq!(last_label(&h).as_deref(), Some("Create Prefab Cube"));

    // A second instance, dropped where the camera looks.
    h.state_mut().add_asset(&file);
    frames(&mut h, 2);
    let instances = |h: &Harness<'static, App>| {
        let s = h.state().scene();
        umbara_scene::prefab::instances(
            s,
            &s.get::<PrefabLink>(s.walk()[4])
                .map(|l| l.prefab.0)
                .unwrap_or_default(),
        )
    };
    let all = instances(&h);
    assert_eq!(all.len(), 2);
    let (first, second) = (all[0], all[1]);

    // The second one turns red: an override, worked out when the edit ends.
    h.state_mut().selection_set(second);
    frames(&mut h, 1);
    if let Some(mut mr) = h.state().scene().get::<MeshRenderer>(second) {
        mr.color = Color::rgb(1.0, 0.0, 0.0);
        h.state_mut().scene_mut().insert(second, mr);
    }
    frames(&mut h, 2);
    let overrides = h
        .state()
        .scene()
        .get::<PrefabLink>(second)
        .map(|l| l.overrides);
    assert!(overrides.is_some_and(|o| o.iter().any(|p| p.starts_with("Mesh Renderer.color"))));

    // The prefab's file changes (as when it's edited in prefab mode): both follow, except the
    // red one's colour.
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let mut p = umbara_scene::prefab::Prefab::from_ron("x", &text).map(|p| p.data);
    if let Ok(data) = &mut p {
        for c in &mut data.entities[0].components {
            if let umbara_scene::registry::ComponentData::MeshRenderer(m) = c {
                m.color = Color::rgb(0.0, 0.0, 1.0);
                m.mesh = umbara_scene::components::MeshRef::new("builtin:sphere");
            }
        }
        let _ = std::fs::write(&file, umbara_scene::data_to_ron(data).unwrap_or_default());
    }
    h.state_mut().refresh();
    frames(&mut h, 2);
    assert_eq!(mesh_color(&h, first), Some([0.0, 0.0, 1.0]));
    assert_eq!(mesh_color(&h, second), Some([1.0, 0.0, 0.0]));
    let sphere = |h: &Harness<'static, App>, e| {
        h.state()
            .scene()
            .get::<MeshRenderer>(e)
            .is_some_and(|m| m.mesh.0 == "builtin:sphere")
    };
    assert!(sphere(&h, first) && sphere(&h, second));

    // Apply All from the red one: the prefab turns red, and so does the first instance.
    let name = h.state().scene().name(second);
    h.state_mut().scene_mut().set_name(second, "Red Cube");
    h.state_mut().apply_instance("Red Cube");
    frames(&mut h, 2);
    assert_eq!(mesh_color(&h, first), Some([1.0, 0.0, 0.0]));
    assert_eq!(h.state().scene().name(first), "Red Cube");
    // And Ctrl+Z takes the apply back in the scene.
    ctrl(&mut h, Key::Z);
    assert_eq!(h.state().scene().name(first), name);
    let _ = std::fs::remove_dir_all(dir);
}

fn click(h: &mut Harness<'static, App>, x: f32, y: f32) {
    let pos = egui::pos2(x, y);
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.step();
    }
    frames(h, 2);
}

#[test]
fn the_game_has_the_keyboard_only_while_its_view_has_the_focus() {
    let (mut h, dir) = editor("focus");
    assert!(!h.state().game_has_focus());
    ctrl(&mut h, Key::P);
    // Play gives the game the focus…
    assert!(h.state().game_has_focus());
    // …a click in the Hierarchy takes it back…
    click(&mut h, 120.0, 500.0);
    assert!(!h.state().game_has_focus());
    // …and one on the game gives it again.
    click(&mut h, 770.0, 400.0);
    assert!(h.state().game_has_focus());
    ctrl(&mut h, Key::P);
    assert!(!h.state().game_has_focus());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn nested_prefabs_and_variants_follow_their_prefabs() {
    use umbara_scene::components::{Color, MeshRenderer};
    use umbara_scene::prefab::{Prefab, base_of, nested};
    let (mut h, dir) = editor("nested");
    let Some(cube_file) = h.state_mut().make_prefab("Cube") else {
        unreachable!("the cube becomes a prefab");
    };
    // A castle holding the cube instance becomes a prefab: the cube stays a nested prefab.
    {
        let s = h.state_mut().scene_mut();
        let castle = s.spawn("Castle", None);
        let Some(cube) = s.find("Cube") else {
            unreachable!()
        };
        s.set_parent(cube, Some(castle), None);
    }
    let Some(castle_file) = h.state_mut().make_prefab("Castle") else {
        unreachable!("the castle becomes a prefab");
    };
    let read = |p: &std::path::Path| {
        Prefab::from_ron("x", &std::fs::read_to_string(p).unwrap_or_default()).map(|p| p.data)
    };
    let cube_guid =
        std::fs::read_to_string(cube_file.with_extension("uprefab.meta")).unwrap_or_default();
    assert!(read(&castle_file).is_ok_and(|d| nested(&d).len() == 1));
    // A variant of the cube.
    h.state_mut().make_variant(&cube_file);
    let variant_file = cube_file.with_file_name("Cube Variant.uprefab");
    assert!(read(&variant_file).is_ok_and(|d| base_of(&d).is_some()));

    // The cube prefab turns blue: the castle's file, the variant and the castle in the scene
    // follow.
    if let Ok(mut data) = read(&cube_file) {
        for c in &mut data.entities[0].components {
            if let umbara_scene::registry::ComponentData::MeshRenderer(m) = c {
                m.color = Color::rgb(0.0, 0.0, 1.0);
            }
        }
        let _ = std::fs::write(
            &cube_file,
            umbara_scene::data_to_ron(&data).unwrap_or_default(),
        );
    }
    h.state_mut().refresh();
    frames(&mut h, 2);
    let blue = |d: &umbara_scene::SceneData, name: &str| {
        let s = umbara_scene::Scene::from_data("x", d);
        s.find(name)
            .and_then(|e| s.get::<MeshRenderer>(e))
            .is_some_and(|m| m.color == Color::rgb(0.0, 0.0, 1.0))
    };
    assert!(
        read(&castle_file).is_ok_and(|d| blue(&d, "Cube")),
        "{cube_guid}"
    );
    assert!(read(&variant_file).is_ok_and(|d| blue(&d, "Cube")));
    let s = h.state().scene();
    assert!(
        s.find("Cube")
            .and_then(|e| s.get::<MeshRenderer>(e))
            .is_some_and(|m| m.color == Color::rgb(0.0, 0.0, 1.0))
    );

    // In the cube's prefab mode, a castle (which holds a cube) can't be placed.
    h.state_mut().open_prefab(&cube_file);
    frames(&mut h, 2);
    let before = h.state().scene().walk().len();
    h.state_mut().add_asset(&castle_file);
    frames(&mut h, 2);
    assert_eq!(h.state().scene().walk().len(), before);
    let _ = std::fs::remove_dir_all(dir);
}

/// Clicking an asset the Inspector shows shows it again after the Inspector went to an
/// entity, even though it stayed selected in the Project panel.
#[test]
fn clicking_the_selected_asset_again_inspects_it_again() {
    let (mut h, dir) = editor("reinspect");
    let root = dir.join("Test");
    let file = root.join("Assets/Bouncy.uphysmat");
    assert!(std::fs::write(&file, "(bounciness: 0.8)").is_ok());
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.get_by_label("Bouncy.uphysmat").click();
    frames(&mut h, 2);
    let shown = |h: &Harness<'static, App>| {
        h.state()
            .inspected_asset()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    };
    assert_eq!(shown(&h).as_deref(), Some("Bouncy.uphysmat"));
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    assert_eq!(shown(&h), None, "the entity took the Inspector");
    h.get_by_label("Bouncy.uphysmat").click();
    frames(&mut h, 2);
    assert_eq!(shown(&h).as_deref(), Some("Bouncy.uphysmat"), "shown again");
    let _ = std::fs::remove_dir_all(dir);
}

/// Ctrl+K finds an entity by a few of its letters; Enter selects it. With `>` (Ctrl+Shift+K),
/// commands: Enter runs one.
#[test]
fn quick_open_finds_entities_and_runs_commands() {
    let (mut h, dir) = editor("quick");
    assert_eq!(h.state().selected_name(), None);
    ctrl(&mut h, Key::K);
    h.event(egui::Event::Text("dirlig".into()));
    frames(&mut h, 2);
    press(&mut h, Key::Enter);
    assert_eq!(
        h.state().selected_name().as_deref(),
        Some("Directional Light")
    );
    // The Command Palette: "Create Empty" makes an entity.
    let before = h.state().scene().walk().len();
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::K);
    frames(&mut h, 2);
    h.event(egui::Event::Text("create empty".into()));
    frames(&mut h, 2);
    press(&mut h, Key::Enter);
    assert_eq!(h.state().scene().walk().len(), before + 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Deleting an asset something uses asks first, listing what (a material naming the image);
/// Delete Anyway deletes it. One nothing uses goes at once.
#[test]
fn deleting_a_used_asset_asks_first() {
    let (mut h, dir) = editor("refs");
    let assets = dir.join("Test/Assets");
    let _ = std::fs::write(assets.join("loose.txt"), "nobody uses me");
    let _ = std::fs::write(assets.join("rock.png"), b"pretend");
    let _ = std::fs::write(assets.join("rock.png.meta"), "guid = \"rockguid\"\n");
    let _ = std::fs::write(assets.join("Rock.umat"), "base_map: \"rockguid\"");
    ctrl(&mut h, Key::R);
    h.state_mut().request_delete(&assets.join("loose.txt"));
    frames(&mut h, 2);
    assert!(!assets.join("loose.txt").exists(), "gone at once");
    assert!(h.state().shown_references().is_none());
    h.state_mut().request_delete(&assets.join("rock.png"));
    frames(&mut h, 2);
    assert!(assets.join("rock.png").exists(), "not yet");
    let shown = h
        .state()
        .shown_references()
        .map(|(_, n, deleting)| (n, deleting));
    assert_eq!(shown, Some((1, true)));
    h.get_by_label("Delete Anyway").click();
    frames(&mut h, 3);
    assert!(!assets.join("rock.png").exists());
    assert!(h.state().shown_references().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Delete in the Animation panel (its keys' own Delete) doesn't delete the scene's selection.
#[test]
fn scene_shortcuts_wait_while_another_panel_has_the_keys() {
    let (mut h, dir) = editor("panelkeys");
    assert!(h.state_mut().select("Cube"));
    // The Animation tab, at the bottom.
    click(&mut h, 328.0, 682.0);
    press(&mut h, Key::Delete);
    assert_eq!(count(&h, "Cube"), 1, "the cube stays");
    // Back in the Hierarchy (its Main Camera row), Delete deletes it.
    click(&mut h, 110.0, 171.0);
    assert!(h.state_mut().select("Cube"));
    press(&mut h, Key::Delete);
    assert_eq!(count(&h, "Cube"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The controller's Inspector edits blend trees and layers, and a clip's its events.
#[test]
fn animation_inspectors_edit_blend_trees_layers_and_events() {
    use umbara_scene::animation::{AnimationClip, AnimationEvent};
    use umbara_scene::animator::{AnimatorController, AnimatorLayer, BlendTree, Parameter, State};
    let (mut h, dir) = editor("animator-ui");
    // Tall enough for the states' rows and the layers below them.
    h.set_size(egui::vec2(1600.0, 1300.0));
    let assets = dir.join("Test/Assets");
    let controller = AnimatorController {
        parameters: vec![Parameter {
            name: "speed".into(),
            ..Default::default()
        }],
        states: vec![State {
            name: "Move".into(),
            blend: Some(BlendTree {
                parameter: "speed".into(),
                motions: Vec::new(),
            }),
            ..Default::default()
        }],
        default_state: "Move".into(),
        layers: vec![AnimatorLayer {
            name: "Upper".into(),
            mask: vec!["Spine".into()],
            ..Default::default()
        }],
        ..Default::default()
    };
    let hero = assets.join("Hero.uanimator");
    assert!(std::fs::write(&hero, controller.to_ron()).is_ok());
    let clip = AnimationClip {
        rest: Vec::new(),
        events: vec![AnimationEvent {
            time: 0.5,
            name: "step".into(),
            value: String::new(),
        }],
        ..Default::default()
    };
    let walk = assets.join("Walk.uanim");
    assert!(std::fs::write(&walk, clip.to_ron()).is_ok());
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.get_by_label("Hero.uanimator").click();
    frames(&mut h, 2);
    let read = || {
        AnimatorController::from_ron(&std::fs::read_to_string(&hero).unwrap_or_default())
            .unwrap_or_default()
    };
    h.get_by_label("Add Motion").click();
    frames(&mut h, 3);
    let back = read();
    assert_eq!(
        back.states[0].blend.as_ref().map(|b| b.motions.len()),
        Some(1),
        "a motion added"
    );
    h.get_by_label("Add Layer").click();
    frames(&mut h, 3);
    assert_eq!(read().layers.len(), 2);
    assert_eq!(read().layers[0].mask, ["Spine"]);
    h.get_by_label("Walk.uanim").click();
    frames(&mut h, 2);
    h.get_by_label("Add Event").click();
    frames(&mut h, 3);
    let back = AnimationClip::from_ron(&std::fs::read_to_string(&walk).unwrap_or_default());
    assert_eq!(back.map(|c| c.events.len()).ok(), Some(2));
    let _ = std::fs::remove_dir_all(dir);
}

/// A sprite sheet's Inspector makes a clip of its frames in turn, beside it.
#[test]
fn sprite_sheets_make_frame_clips() {
    use umbara_scene::animation::{AnimationClip, KeyValue};
    let (mut h, dir) = editor("sprites");
    let assets = dir.join("Test/Assets");
    let img = image::RgbaImage::from_pixel(8, 4, image::Rgba([200, 50, 50, 255]));
    assert!(img.save(assets.join("Walk.png")).is_ok());
    // A sheet of 4 × 2 frames, as its .meta says.
    let guid = "5a1e0000walk";
    let meta = format!(
        "guid = \"{guid}\"

[texture]
columns = 4
rows = 2
"
    );
    assert!(std::fs::write(assets.join("Walk.png.meta"), meta).is_ok());
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.get_by_label("Walk.png").click();
    frames(&mut h, 2);
    h.get_by_label("Create Clip").click();
    frames(&mut h, 3);
    let text = std::fs::read_to_string(assets.join("Walk Frames.uanim")).unwrap_or_default();
    let clip = AnimationClip::from_ron(&text);
    let Ok(clip) = clip else {
        unreachable!("{:?}", clip.err());
    };
    assert_eq!(clip.tracks.len(), 2);
    let keys = &clip.tracks[0].keys;
    assert_eq!(keys.len(), 9, "8 frames, the last held");
    assert_eq!(keys[3].value, KeyValue::Text(format!("{guid}#f3")));
    assert!(
        (clip.length() - 8.0 / 12.0).abs() < 1e-4,
        "{}",
        clip.length()
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A script with a curve, a gradient, a layer mask and more asset fields shows them in the
/// inspector, and plays with them.
#[test]
fn script_curve_gradient_and_mask_fields_show_and_play() {
    let (mut h, dir) = editor("curve-fields");
    let script = dir.join("Test/Assets/Scripts/Rotator.luau");
    let _ = std::fs::write(
        &script,
        r#"--!strict
local Rotator = GameScript()
Rotator.height = Curve({ { 0, 0 }, { 0.5, 1 }, { 1, 0 } }, true)
Rotator.tint = Gradient({ { 0, Color(1, 0, 0) }, { 1, Color(0, 0, 1), 0.5 } })
Rotator.ground = LayerMask()
Rotator.skin = Material()
Rotator.body = Mesh()
function Rotator:update(dt: number)
    local c = self.tint:evaluate(0.5)
    self.transform.position = vector.create(c.x, self.height:evaluate(0.5), 0)
end
return Rotator
"#,
    );
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.state_mut().drop_asset_on(&script, "Cube");
    frames(&mut h, 2);
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 4);
    ctrl(&mut h, Key::P);
    frames(&mut h, 6);
    let p = {
        let s = h.state().scene();
        s.find("Cube").map(|c| s.transform(c).position)
    };
    let Some(p) = p else {
        unreachable!("the cube is there");
    };
    assert!((p.y - 1.0).abs() < 1e-4 && (p.x - 0.5).abs() < 1e-4, "{p}");
    ctrl(&mut h, Key::P);
    let _ = std::fs::remove_dir_all(dir);
}

/// A script's Graph field is drawn in the inspector from the entity's values (its peak named
/// above it, its caption under it), again when a value changes; the scene keeps no value for it.
#[test]
fn script_graphs_are_drawn_from_the_entitys_values() {
    let (mut h, dir) = editor("graph-field");
    let script = dir.join("Test/Assets/Scripts/Rotator.luau");
    let _ = std::fs::write(
        &script,
        r#"--!strict
local Rotator = GameScript()
Rotator.power = Range(100, 10, 500)
Rotator.curve = Graph(function(self)
    local pts = {}
    for i = 0, 10 do
        table.insert(pts, { i * 1000, self.power * (1 - math.abs(i - 5) / 10) })
    end
    return { { name = "Power", unit = "kW", points = pts }, x_unit = "rpm", caption = "Peak in the middle" }
end)
return Rotator
"#,
    );
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.state_mut().drop_asset_on(&script, "Cube");
    frames(&mut h, 2);
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 4);
    assert!(
        h.query_by_label("Power 100 kW at 5000 rpm").is_some(),
        "the peak, named"
    );
    assert!(
        h.query_by_label("Peak in the middle").is_some(),
        "the caption"
    );
    // Another value: drawn again.
    {
        let s = h.state_mut().scene_mut();
        let cube = s.find("Cube");
        let scripts = cube.and_then(|c| s.get::<umbara_scene::components::Scripts>(c));
        let (Some(cube), Some(mut scripts)) = (cube, scripts) else {
            unreachable!("the cube has its script");
        };
        scripts.slots[0].set_field(
            "power",
            umbara_scene::components::ScriptValue::Number(300.0),
        );
        s.insert(cube, scripts);
    }
    frames(&mut h, 3);
    assert!(
        h.query_by_label("Power 300 kW at 5000 rpm").is_some(),
        "drawn again"
    );
    let s = h.state().scene();
    let kept = s
        .find("Cube")
        .and_then(|c| s.get::<umbara_scene::components::Scripts>(c))
        .map(|sc| {
            sc.slots[0]
                .fields
                .iter()
                .map(|f| f.name.clone())
                .collect::<Vec<_>>()
        });
    assert_eq!(
        kept,
        Some(vec!["power".to_owned()]),
        "nothing kept for the graph"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A whole number's slider (`integer = true`) sets whole numbers where another sets
/// fractions: both clicked at the same place along their tracks.
#[test]
fn integer_sliders_set_whole_numbers() {
    let (mut h, dir) = editor("integer-field");
    let script = dir.join("Test/Assets/Scripts/Rotator.luau");
    let _ = std::fs::write(
        &script,
        r#"--!strict
local Rotator = GameScript()
Rotator.level = Field(Range(3, 0, 5), { integer = true })
Rotator.share = Range(3, 0, 5)
return Rotator
"#,
    );
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.state_mut().drop_asset_on(&script, "Cube");
    frames(&mut h, 2);
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 4);
    let mut sliders: Vec<egui::Rect> = h
        .get_all_by_role(egui::accesskit::Role::Slider)
        .map(|n| n.rect())
        .collect();
    sliders.sort_by(|a, b| a.top().total_cmp(&b.top()));
    assert_eq!(sliders.len(), 2, "level and share");
    // The same place along each track (it ends before the value's box).
    for r in &sliders {
        let track = r.width() - 62.0;
        click(&mut h, r.left() + 6.0 + 0.43 * (track - 12.0), r.center().y);
        frames(&mut h, 2);
    }
    let field = |h: &Harness<'static, App>, name: &str| {
        let s = h.state().scene();
        s.find("Cube")
            .and_then(|c| s.get::<umbara_scene::components::Scripts>(c))
            .and_then(|sc| sc.slots[0].field(name).cloned())
    };
    use umbara_scene::components::ScriptValue::Number;
    let (Some(Number(level)), Some(Number(share))) = (field(&h, "level"), field(&h, "share"))
    else {
        unreachable!("both set");
    };
    assert!(share.fract() != 0.0 && share != 3.0, "a fraction: {share}");
    assert_eq!(level, share.round(), "the same place, whole");
    let _ = std::fs::remove_dir_all(dir);
}

/// Window > Lighting is a tab beside the Inspector; its edits are undone and redone, and
/// leave the scene unsaved.
#[test]
fn lighting_is_a_tab_whose_edits_are_undone() {
    let (mut h, dir) = editor("lighting");
    h.state_mut().open_lighting();
    frames(&mut h, 3);
    assert!(
        h.query_by_label("Bake Reflection Probes").is_some(),
        "the tab shows"
    );
    let fog = h.state().scene().settings.lighting.fog;
    // The tab's checkboxes, top to bottom: fog's, then realtime global illumination's.
    let boxes = |h: &Harness<'static, App>| {
        let mut b: Vec<egui::Pos2> = h
            .get_all_by_role(egui::accesskit::Role::CheckBox)
            .map(|n| n.rect().center())
            .collect();
        b.sort_by(|a, b| a.y.total_cmp(&b.y));
        b
    };
    let b = boxes(&h);
    assert!(b.len() >= 2, "{} checkboxes", b.len());
    click(&mut h, b[1].x, b[1].y);
    frames(&mut h, 3);
    assert!(h.state().scene().settings.realtime_gi.enabled, "turned on");
    ctrl(&mut h, Key::Z);
    assert!(!h.state().scene().settings.realtime_gi.enabled, "undone");
    let b = boxes(&h);
    click(&mut h, b[0].x, b[0].y);
    frames(&mut h, 3);
    assert_eq!(h.state().scene().settings.lighting.fog, !fog);
    assert_eq!(last_label(&h).as_deref(), Some("Edit Lighting"));
    assert!(h.state().is_dirty());
    ctrl(&mut h, Key::Z);
    assert_eq!(h.state().scene().settings.lighting.fog, fog);
    assert!(!h.state().is_dirty());
    ctrl(&mut h, Key::Y);
    assert_eq!(h.state().scene().settings.lighting.fog, !fog);
    // Closed, the Inspector is all there is again.
    h.get_by_label("Close the Lighting tab").click();
    frames(&mut h, 2);
    assert!(h.query_by_label("Bake Reflection Probes").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Window > Impostor Generator opens, says what the atlas will be and waits for a source:
/// an entity dragged onto it from the Hierarchy.
#[test]
fn the_impostor_generator_opens() {
    use umbara_editor::impostor::Source;
    let (mut h, dir) = editor("impostor");
    h.state_mut().open_impostor_generator();
    frames(&mut h, 3);
    assert!(h.query_by_label("Generate").is_some());
    assert!(
        h.query_by_label_contains("40 views of 288 pixels")
            .is_some(),
        "the default atlas"
    );
    assert_eq!(h.state().impostor_source(), &Source::None);
    // The Cube's row, onto the Source field.
    let from = h.get_by_label("Cube").rect().center();
    let to = h.get_by_label("None").rect().center();
    h.hover_at(from);
    h.drag_at(from);
    frames(&mut h, 2);
    for i in 1..=10 {
        h.hover_at(from + (to - from) * (i as f32 / 10.0));
        frames(&mut h, 1);
    }
    h.drop_at(to);
    frames(&mut h, 3);
    let Some(cube) = h.state().scene().find("Cube") else {
        unreachable!("the default scene has a cube");
    };
    let id = h.state().scene().id(cube);
    assert_eq!(h.state().impostor_source(), &Source::Entity(id));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A built-in shader copied into the project: a .ushader beside the material, which uses it;
/// undone, the material goes back to the built-in one.
#[test]
fn built_in_shaders_are_copied_into_the_project() {
    let (mut h, dir) = editor("copy-shader");
    let root = h.state().project_root().unwrap_or_default();
    let material = root.join("Assets/Materials/Cel.umat");
    let text = "(shader: \"builtin:toon\")";
    assert!(std::fs::write(&material, text).is_ok());
    frames(&mut h, 2);
    h.state_mut().copy_builtin_shader(&material, "builtin:toon");
    frames(&mut h, 3);
    let copy = root.join("Assets/Materials/Toon.ushader");
    let code = std::fs::read_to_string(&copy).unwrap_or_default();
    assert!(code.starts_with("shader \"Toon\""), "{code}");
    let now = std::fs::read_to_string(&material).unwrap_or_default();
    assert!(
        !now.contains("builtin:toon"),
        "the material uses the copy: {now}"
    );
    assert_eq!(
        last_label(&h).as_deref(),
        Some("Copy Toon Shader to Project")
    );
    ctrl(&mut h, Key::Z);
    let back = std::fs::read_to_string(&material).unwrap_or_default();
    assert!(back.contains("builtin:toon"), "{back}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Inspector keeps its width with an entity shown, alone and several at once: what it
/// shows never needs more than it has (a panel grows to fit what's wider).
#[test]
fn the_inspector_keeps_its_width() {
    let (mut h, dir) = editor("inspector-width");
    let width = |h: &Harness<'static, App>| h.state().inspector_rect().map_or(0.0, |r| r.width());
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 3);
    let first = width(&h);
    assert!(first > 0.0);
    frames(&mut h, 30);
    assert!(
        (width(&h) - first).abs() < 0.5,
        "{first} became {}",
        width(&h)
    );
    // Several selected.
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    frames(&mut h, 30);
    assert!(
        (width(&h) - first).abs() < 0.5,
        "{first} became {}",
        width(&h)
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Reset Layout puts a resized panel back at its first size.
#[test]
fn reset_layout_puts_the_panels_back() {
    let (mut h, dir) = editor("reset-layout");
    let width = |h: &Harness<'static, App>| h.state().inspector_rect().map_or(0.0, |r| r.width());
    frames(&mut h, 2);
    let first = width(&h);
    // Resized (as dragging its edge leaves it).
    let id = egui::Id::new("inspector-panel");
    let Some(mut state) = egui::PanelState::load(&h.ctx, id) else {
        unreachable!("the Inspector's panel is shown")
    };
    state.outer_rect.min.x -= 200.0;
    h.ctx.data_mut(|d| d.insert_persisted(id, state));
    frames(&mut h, 3);
    assert!(width(&h) > first + 150.0, "{first} to {}", width(&h));
    let ctx = h.ctx.clone();
    h.state_mut().reset_layout(&ctx);
    frames(&mut h, 3);
    assert!((width(&h) - first).abs() < 1.0, "{first} to {}", width(&h));
    let _ = std::fs::remove_dir_all(dir);
}

/// Opening a project shows the loading window until its scene is ready: the models its
/// instances come from imported, the instances brought up to date with them, what the scene
/// asks for as it's first drawn imported too, nothing to undo. Told not to wait, it goes.
#[test]
fn opening_a_project_shows_the_loading_window_until_its_scene_is_ready() {
    let (mut h, dir) = editor("loading");
    let model = dir.join("Test/Assets/tri.gltf");
    let _ = std::fs::write(&model, TRIANGLE_GLTF);
    assert!(h.state_mut().import(&model).is_some());
    h.state_mut().add_asset(&model);
    frames(&mut h, 2);
    // The model's node taken out, and the scene saved so: what the model has comes back when
    // the instance is brought up to date with it.
    let Some(tri) = h.state().scene().find("Tri") else {
        unreachable!("placed");
    };
    h.state_mut().scene_mut().despawn(tri);
    frames(&mut h, 2);
    ctrl(&mut h, Key::S);
    assert!(!h.state().is_dirty(), "saved");
    let root = h.state().project_root().unwrap_or_default();
    h.state_mut().start_opening_project(&root);
    frames(&mut h, 1);
    assert!(h.state().is_loading());
    assert!(
        h.query_by_label("Opening Test").is_some(),
        "the window shows"
    );
    let mut n = 0;
    while h.state().is_loading() && n < 500 {
        frames(&mut h, 1);
        std::thread::sleep(std::time::Duration::from_millis(5));
        n += 1;
    }
    assert!(!h.state().is_loading(), "done");
    assert!(!h.state().is_importing(), "with nothing left importing");
    frames(&mut h, 1);
    assert!(
        h.query_by_label("Opening Test").is_none(),
        "the window is gone"
    );
    let scene = h.state().scene();
    assert!(scene.find("tri").is_some(), "the scene that was open");
    assert!(
        scene.find("Tri").is_some(),
        "its instance up to date with the model"
    );
    assert!(!h.state().is_dirty());
    assert_eq!(last_label(&h), None, "nothing to undo");
    // Opened again, and told not to wait for what the scene asks for as it's drawn.
    h.state_mut().start_opening_project(&root);
    let mut n = 0;
    while h.query_by_label("Don't wait").is_none() && h.state().is_loading() && n < 500 {
        frames(&mut h, 1);
        n += 1;
    }
    let Some(button) = h.query_by_label("Don't wait").map(|n| n.rect().center()) else {
        unreachable!("the window offers not to wait once the scene is drawn");
    };
    click(&mut h, button.x, button.y);
    frames(&mut h, 1);
    assert!(!h.state().is_loading(), "it went");
    let _ = std::fs::remove_dir_all(dir);
}

/// An entity dragged from the Hierarchy onto a script's entity field sets it; the selection
/// (whose script it is) stays, and the edit is undone in one step.
#[test]
fn entities_are_dragged_onto_script_fields() {
    use umbara_scene::components::{ScriptRef, ScriptSlot, ScriptValue, Scripts};
    let (mut h, dir) = editor("drag-field");
    let script = dir.join("Test/Assets/Scripts/Turret.luau");
    let text = "local Turret = GameScript()\nTurret.target = Entity()\nreturn Turret\n";
    assert!(std::fs::write(&script, text).is_ok());
    let Some(guid) = h.state_mut().import(&script) else {
        unreachable!("the script is an asset");
    };
    let Some(camera) = h.state().scene().find("Main Camera") else {
        unreachable!("the default scene has a camera");
    };
    h.state_mut().scene_mut().insert(
        camera,
        Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new(guid))],
        },
    );
    assert!(h.state_mut().select("Main Camera"));
    frames(&mut h, 6);
    let from = h.get_by_label("Cube").rect().center();
    let to = h.get_by_label("Entity: None").rect().center();
    h.hover_at(from);
    h.drag_at(from);
    frames(&mut h, 2);
    for i in 1..=10 {
        h.hover_at(from + (to - from) * (i as f32 / 10.0));
        frames(&mut h, 1);
    }
    h.drop_at(to);
    frames(&mut h, 3);
    let target = |h: &Harness<'static, App>| {
        let s = h.state().scene();
        s.get::<Scripts>(camera)
            .and_then(|sc| {
                sc.slots[0]
                    .fields
                    .iter()
                    .find(|f| f.name == "target")
                    .cloned()
            })
            .map(|f| f.value)
    };
    let Some(cube) = h.state().scene().find("Cube") else {
        unreachable!("the default scene has a cube");
    };
    let cube_id = h.state().scene().id(cube);
    assert_eq!(target(&h), Some(ScriptValue::Entity(Some(cube_id))));
    assert_eq!(h.state().selected_name().as_deref(), Some("Main Camera"));
    assert!(h.query_by_label("Entity: Cube").is_some());
    ctrl(&mut h, Key::Z);
    assert_ne!(target(&h), Some(ScriptValue::Entity(Some(cube_id))));
    let _ = std::fs::remove_dir_all(dir);
}

/// A post-processing profile edited under its volume in the Inspector: the file changes, and
/// Undo and Redo take it back and forth.
#[test]
fn post_processing_edits_are_undone() {
    let (mut h, dir) = editor("post-undo");
    let file = dir.join("Test/Assets/Settings/Post Process.upost");
    // A profile with bloom (sliders to drag; a new project's has no effects).
    let mut bloom = umbara_scene::components::PostProfile::default();
    bloom.set_effect("bloom", true);
    let _ = std::fs::write(&file, bloom.to_ron());
    frames(&mut h, 4);
    assert!(h.state_mut().select("Post Process Volume"));
    frames(&mut h, 4);
    let read = || std::fs::read_to_string(&file).unwrap_or_default();
    let before = read();
    // The profile's last slider, dragged.
    let Some(r) = h
        .get_all_by_role(egui::accesskit::Role::Slider)
        .map(|n| n.rect())
        .max_by(|a, b| a.top().total_cmp(&b.top()))
    else {
        unreachable!("the profile has sliders");
    };
    let from = r.center();
    h.hover_at(from);
    h.drag_at(from);
    frames(&mut h, 2);
    for i in 1..=8 {
        h.hover_at(from + egui::vec2(i as f32 * 10.0, 0.0));
        frames(&mut h, 1);
    }
    h.drop_at(from + egui::vec2(80.0, 0.0));
    frames(&mut h, 4);
    let after = read();
    assert_ne!(after, before, "the profile changed");
    assert_eq!(last_label(&h).as_deref(), Some("Edit Post Process.upost"));
    ctrl(&mut h, Key::Z);
    assert_eq!(read(), before);
    ctrl(&mut h, Key::Y);
    assert_eq!(read(), after);
    let _ = std::fs::remove_dir_all(dir);
}

/// Entity > Spline > Road (as its menu makes it): a spline with a road laid along it, drawn by a renderer and
/// solid (its collider takes the road's mesh); undone in one step.
#[test]
fn roads_are_made_from_the_entity_menu() {
    use umbara_scene::components::{Collider, ColliderShape, MeshRenderer};
    use umbara_scene::spline::{Spline, SplineMesh};
    let (mut h, dir) = editor("road");
    let before = h.state().scene().walk().len();
    h.state_mut().create_entity(umbara_editor::Create::Road);
    frames(&mut h, 3);
    let scene = h.state().scene();
    let Some(road) = scene.find("Road") else {
        unreachable!("made");
    };
    assert!(
        scene
            .get::<Spline>(road)
            .is_some_and(|s| s.points.len() == 3)
    );
    assert!(scene.get::<SplineMesh>(road).is_some_and(|m| m.enabled));
    assert!(scene.get::<MeshRenderer>(road).is_some());
    assert!(
        scene
            .get::<Collider>(road)
            .is_some_and(|c| c.shape == ColliderShape::Mesh)
    );
    assert_eq!(h.state().selected_name().as_deref(), Some("Road"));
    ctrl(&mut h, Key::Z);
    assert_eq!(h.state().scene().walk().len(), before);
    let _ = std::fs::remove_dir_all(dir);
}

/// Selecting an entity elsewhere (the Scene view, a script field) scrolls the Hierarchy to
/// it: its row shows, however far down the list it is.
#[test]
fn the_hierarchy_scrolls_to_what_is_selected() {
    let (mut h, dir) = editor("scroll to selection");
    for i in 0..80 {
        h.state_mut().scene_mut().spawn(&format!("Thing {i}"), None);
    }
    frames(&mut h, 3);
    let shown = |h: &Harness<'static, App>| {
        h.query_by_label("Thing 79")
            .is_some_and(|n| n.rect().max.y > 0.0 && n.rect().max.y < 940.0)
    };
    assert!(!shown(&h), "far down the list");
    assert!(h.state_mut().select("Thing 79"));
    frames(&mut h, 4);
    assert!(shown(&h), "scrolled to");
    let _ = std::fs::remove_dir_all(dir);
}

/// A search box's cross clears what was typed: the Hierarchy lists everything again.
#[test]
fn search_boxes_clear_with_their_cross() {
    let (mut h, dir) = editor("search clear");
    frames(&mut h, 3);
    assert!(
        h.query_by_label("Clear search").is_none(),
        "nothing to clear"
    );
    h.state_mut().set_hierarchy_filter("zzz");
    frames(&mut h, 3);
    assert!(h.query_by_label("Cube").is_none(), "filtered out");
    h.get_by_label("Clear search").click();
    frames(&mut h, 3);
    assert!(h.query_by_label("Cube").is_some(), "listed again");
    let _ = std::fs::remove_dir_all(dir);
}

/// With an entity selected that has no Animation, the Animation panel makes it one (a clip
/// in Assets/Animations, and the component playing it); the Animator tab does the same with
/// a controller and an Animator, and shows it. Undo takes the components away.
#[test]
fn animations_and_animators_are_made_for_the_selection() {
    use umbara_scene::components::{Animation, Animator};
    let (mut h, dir) = editor("make-animations");
    let root = dir.join("Test");
    assert!(h.state_mut().select("Cube"));
    h.state_mut().open_animation_tab();
    frames(&mut h, 3);
    h.get_by_label("Create Animation").click();
    frames(&mut h, 3);
    let cube = |h: &Harness<'static, App>| h.state().scene().find("Cube");
    let clip = cube(&h)
        .and_then(|e| h.state().scene().get::<Animation>(e))
        .map(|a| a.clip.0);
    assert!(clip.is_some_and(|g| !g.is_empty()), "the Cube plays a clip");
    assert!(root.join("Assets/Animations/Cube.uanim").exists());

    h.state_mut().open_animator_tab();
    frames(&mut h, 3);
    assert_eq!(h.state().animator_tab_controller(), None);
    h.get_by_label("Create Animator Controller").click();
    frames(&mut h, 3);
    let made = root.join("Assets/Animations/Cube.uanimator");
    assert!(made.exists());
    assert!(
        cube(&h)
            .and_then(|e| h.state().scene().get::<Animator>(e))
            .is_some_and(|a| !a.controller.guid().is_empty()),
        "the Cube has an Animator playing it"
    );
    assert_eq!(h.state().animator_tab_controller(), Some(made.as_path()));

    // Another entity, with none: the tab says so again.
    assert!(h.state_mut().select("Ground"));
    frames(&mut h, 3);
    assert_eq!(h.state().animator_tab_controller(), None);
    let _ = h.get_by_label("Create Animator Controller");

    // Back on the Cube: its controller.
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 3);
    assert_eq!(h.state().animator_tab_controller(), Some(made.as_path()));
    ctrl(&mut h, Key::Z);
    let animator = cube(&h).and_then(|e| h.state().scene().get::<Animator>(e));
    assert!(animator.is_none(), "undone");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a prefab instance would bring back (an entity of the prefab under the instance's
/// top) isn't deleted: it says so; the instance itself, and what was added to it, are.
#[test]
fn parts_of_prefab_instances_are_not_deleted() {
    let (mut h, dir) = editor("instance-parts");
    {
        let s = h.state_mut().scene_mut();
        let lamp = s.spawn("Lamp", None);
        s.spawn("Bulb", Some(lamp));
    }
    if h.state_mut().make_prefab("Lamp").is_none() {
        unreachable!("the lamp becomes a prefab");
    }
    frames(&mut h, 2);
    assert!(h.state_mut().select("Bulb"));
    frames(&mut h, 1);
    press(&mut h, Key::Delete);
    assert!(
        h.state().scene().find("Bulb").is_some(),
        "the prefab's bulb stays"
    );
    // Something added to the instance goes.
    {
        let s = h.state_mut().scene_mut();
        let Some(lamp) = s.find("Lamp") else {
            unreachable!()
        };
        s.spawn("Shade", Some(lamp));
    }
    assert!(h.state_mut().select("Shade"));
    frames(&mut h, 1);
    press(&mut h, Key::Delete);
    assert!(h.state().scene().find("Shade").is_none());
    // And the whole instance.
    assert!(h.state_mut().select("Lamp"));
    frames(&mut h, 1);
    press(&mut h, Key::Delete);
    assert!(h.state().scene().find("Lamp").is_none());
    assert!(h.state().scene().find("Bulb").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// A text's alignments are two groups of buttons on one row: clicking them sets them.
#[test]
fn text_alignment_is_set_with_buttons() {
    use umbara_scene::components::{Canvas, TextAlign, TextVAlign, UiRect, UiText};
    let (mut h, dir) = editor("text-align");
    {
        let s = h.state_mut().scene_mut();
        let canvas = s.spawn("Canvas", None);
        s.insert(canvas, Canvas::default());
        let title = s.spawn("Title", Some(canvas));
        s.insert(title, UiRect::default());
        s.insert(title, UiText::default());
    }
    assert!(h.state_mut().select("Title"));
    frames(&mut h, 2);
    h.get_by_label("Right").click();
    frames(&mut h, 2);
    h.get_by_label("Bottom").click();
    frames(&mut h, 2);
    let text = h
        .state()
        .scene()
        .find("Title")
        .and_then(|e| h.state().scene().get::<UiText>(e));
    assert_eq!(
        text.map(|t| (t.align, t.vertical_align)),
        Some((TextAlign::Right, TextVAlign::Bottom))
    );
    let _ = std::fs::remove_dir_all(dir);
}
