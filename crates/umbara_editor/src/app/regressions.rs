//! The editor's state through what was found wrong with it before 0.1.1: the Animation
//! window's preview, the Inspector's lock, Apply to Prefab's undo, what each project and
//! scene keeps, the work done while nothing changes.

use super::*;
use egui_kittest::Harness;

type H = Harness<'static, App>;

/// A new project (`tag`), open in an editor; and the folder it's in (removed by the test).
fn editor(tag: &str) -> (H, PathBuf) {
    let parent = std::env::temp_dir().join(format!("umbara-app-{tag}-{}", std::process::id()));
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

fn frames(h: &mut H, n: usize) {
    for _ in 0..n {
        let t = h.ctx.input(|i| i.time) + 1.0 / 60.0;
        h.input_mut().time = Some(t);
        h.step();
    }
}

fn entity(h: &H, name: &str) -> Entity {
    h.state()
        .scene
        .find(name)
        .unwrap_or_else(|| unreachable!("{name} is in the scene"))
}

fn position(h: &H, name: &str) -> Vec3 {
    let e = entity(h, name);
    h.state().scene.transform(e).position
}

/// Moves `name` (as a panel would, compared when the frame ends).
fn move_to(h: &mut H, name: &str, at: Vec3) {
    let e = entity(h, name);
    let s = h.state_mut().scene_mut();
    let mut t = s.transform(e);
    t.position = at;
    s.set_transform(e, t);
}

/// The Animation window previewing the Cube, which the preview moved.
fn preview_moving_the_cube(h: &mut H) -> Vec3 {
    let before = position(h, "Cube");
    let app = h.state_mut();
    let cube = app.scene.find("Cube").unwrap_or_else(|| unreachable!());
    app.timeline.preview = Some(crate::timeline::Preview {
        before: app.scene.to_data(),
        root: app.scene.id(cube),
    });
    move_to(h, "Cube", before + Vec3::new(0.0, 5.0, 0.0));
    frames(h, 2);
    before
}

/// Opening a scene (another, or a new one) or another project ends the Animation window's
/// preview: edits are undoable in it again.
#[test]
fn the_animation_preview_ends_when_another_scene_opens() {
    let (mut h, dir) = editor("preview-scene");
    let main = dir.join("Test/Assets/Scenes/Main.uscene");
    preview_moving_the_cube(&mut h);
    h.state_mut().load_scene(&main);
    assert!(!h.state().timeline.previewing(), "ended by opening a scene");
    preview_moving_the_cube(&mut h);
    h.state_mut().new_scene();
    assert!(!h.state().timeline.previewing(), "ended by a new scene");
    preview_moving_the_cube(&mut h);
    h.state_mut().open_project(&dir.join("Test"));
    assert!(
        !h.state().timeline.previewing(),
        "ended by opening a project"
    );
    // Edits are noted again.
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    move_to(&mut h, "Cube", Vec3::splat(9.0));
    frames(&mut h, 2);
    assert!(h.state().is_dirty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Saving while the Animation window previews saves the scene as it was before the preview,
/// not as the clip posed it.
#[test]
fn saving_during_the_animation_preview_saves_the_scene_unposed() {
    let (mut h, dir) = editor("preview-save");
    let main = dir.join("Test/Assets/Scenes/Main.uscene");
    let before = preview_moving_the_cube(&mut h);
    assert!(h.state_mut().save_scene());
    let text = std::fs::read_to_string(&main).unwrap_or_default();
    let saved = Scene::from_ron("Main".to_owned(), &text);
    let Ok(saved) = saved else {
        unreachable!("{text}");
    };
    let cube = saved.find("Cube").unwrap_or_else(|| unreachable!());
    assert_eq!(saved.transform(cube).position, before);
    assert!(h.state().timeline.previewing(), "the preview goes on");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What the Inspector is locked on is edited as the selection is: undoable, and unsaved.
#[test]
fn edits_through_a_locked_inspector_are_undoable() {
    let (mut h, dir) = editor("lock-undo");
    let cube = entity(&h, "Cube");
    let ground = entity(&h, "Ground");
    let before = position(&h, "Cube");
    {
        let app = h.state_mut();
        app.inspector_lock = Some(Selection::one(cube));
        app.selection.set(Some(ground));
    }
    frames(&mut h, 3);
    assert!(!h.state().is_dirty());
    move_to(&mut h, "Cube", before + Vec3::X);
    frames(&mut h, 3);
    assert!(h.state().is_dirty(), "an edit");
    h.state_mut().undo();
    assert_eq!(position(&h, "Cube"), before, "undone");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Undoing Apply to Prefab puts the prefab's file back as it was.
#[test]
fn undoing_apply_to_prefab_restores_the_prefab_file() {
    let (mut h, dir) = editor("apply-undo");
    let Some(prefab) = h.state_mut().make_prefab("Cube") else {
        unreachable!("the cube becomes a prefab");
    };
    frames(&mut h, 3);
    let made = std::fs::read_to_string(&prefab).unwrap_or_default();
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    let cube = entity(&h, "Cube");
    let s = h.state_mut().scene_mut();
    let Some(mut mr) = s.get::<umbara_scene::components::MeshRenderer>(cube) else {
        unreachable!("the cube is drawn");
    };
    mr.color = umbara_scene::components::Color::rgb(1.0, 0.0, 0.0);
    s.insert(cube, mr);
    frames(&mut h, 3);
    h.state_mut().apply_instance("Cube");
    frames(&mut h, 3);
    let applied = std::fs::read_to_string(&prefab).unwrap_or_default();
    assert_ne!(applied, made, "applied");
    h.state_mut().undo();
    frames(&mut h, 2);
    let undone = std::fs::read_to_string(&prefab).unwrap_or_default();
    assert_eq!(undone, made, "the prefab's file as it was");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A new scene, made while editing a prefab, isn't prefab mode: no way back to show.
#[test]
fn a_new_scene_leaves_prefab_mode() {
    let (mut h, dir) = editor("prefab-new");
    let Some(prefab) = h.state_mut().make_prefab("Cube") else {
        unreachable!("the cube becomes a prefab");
    };
    frames(&mut h, 2);
    h.state_mut().open_prefab(&prefab);
    assert!(h.state().prefab_return.is_some(), "prefab mode");
    h.state_mut().new_scene();
    assert_eq!(h.state().prefab_return, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Another project (or none) doesn't keep what the last one had open: the asset inspected,
/// the Inspector's lock, the editors' files, prefab mode.
#[test]
fn another_project_forgets_the_last_ones_state() {
    let (mut h, dir) = editor("project-state");
    let root = dir.join("Test");
    let Some(prefab) = h.state_mut().make_prefab("Cube") else {
        unreachable!("the cube becomes a prefab");
    };
    let actions = root.join("Assets/Settings");
    let input = std::fs::read_dir(&actions)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|p| AssetKind::of(p) == AssetKind::InputActions);
    frames(&mut h, 2);
    h.state_mut().open_prefab(&prefab);
    {
        let app = h.state_mut();
        let cube = app.scene.walk()[0];
        app.inspector_lock = Some(Selection::one(cube));
        app.inspected_asset = Some(prefab.clone());
        if let Some(input) = &input {
            assert!(app.input_editor.open(input).is_ok());
        }
    }
    h.state_mut().open_project(&root);
    let app = h.state();
    assert_eq!(app.inspector_lock, None);
    assert_eq!(app.inspected_asset, None);
    assert_eq!(app.prefab_return, None);
    assert_eq!(app.input_editor.path(), None);
    assert!(!app.input_editor.open);
    h.state_mut().inspected_asset = Some(prefab);
    h.state_mut().close_project();
    assert_eq!(h.state().inspected_asset, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The scene made again (Stop, the preview's end) leaves the Inspector's lock and the
/// References window on the same entities, found by id.
#[test]
fn the_inspector_lock_follows_its_entities_when_the_scene_is_made_again() {
    let (mut h, dir) = editor("lock-ids");
    {
        let app = h.state_mut();
        // A slot freed and taken again: the new entity's handle isn't the first of its slot.
        let gone = app.scene.spawn("Gone", None);
        app.scene.despawn(gone);
        let kept = app.scene.spawn("Kept", None);
        app.inspector_lock = Some(Selection::one(kept));
        app.references = Some(References {
            path: PathBuf::new(),
            assets: Vec::new(),
            entities: vec![kept],
            deleting: false,
        });
        let data = app.scene.to_data();
        app.replace_scene(Scene::from_data("Main".to_owned(), &data), &[]);
    }
    let app = h.state();
    let names = |list: &[Entity]| -> Vec<String> {
        list.iter()
            .filter(|&&e| app.scene.contains(e))
            .map(|&e| app.scene.name(e))
            .collect()
    };
    let locked = app.inspector_lock.as_ref().map(|l| names(l.as_slice()));
    assert_eq!(locked, Some(vec!["Kept".to_owned()]));
    let listed = app.references.as_ref().map(|r| names(&r.entities));
    assert_eq!(listed, Some(vec!["Kept".to_owned()]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Particle systems keep frames coming only while something moves: emitting, or with
/// particles alive; not once they ran their course, nor switched off.
#[test]
fn only_moving_particles_keep_frames_coming() {
    use umbara_scene::particles::{ParticleSystem, step_all};
    let mut scene = Scene::new("t");
    let e = scene.spawn("Sparks", None);
    scene.insert(
        e,
        ParticleSystem {
            looping: false,
            duration: 0.2,
            rate: 50.0,
            lifetime_min: 0.3,
            lifetime_max: 0.3,
            ..Default::default()
        },
    );
    step_all(&mut scene, 0.05, Vec3::ZERO);
    assert!(particles_moving(&scene), "emitting");
    for _ in 0..8 {
        step_all(&mut scene, 0.05, Vec3::ZERO);
    }
    assert!(
        particles_moving(&scene),
        "stopped emitting, particles still alive"
    );
    for _ in 0..10 {
        step_all(&mut scene, 0.05, Vec3::ZERO);
    }
    assert!(!particles_moving(&scene), "ran its course");
    // Looping, but switched off (its state stays on the entity).
    let mut s = scene.get::<ParticleSystem>(e).unwrap_or_default();
    s.looping = true;
    scene.insert(e, s.clone());
    if let Some(mut p) = umbara_scene::particles::state_mut(&mut scene, e) {
        p.play();
    }
    step_all(&mut scene, 0.05, Vec3::ZERO);
    assert!(particles_moving(&scene), "playing again");
    s.enabled = false;
    scene.insert(e, s);
    assert!(!particles_moving(&scene), "switched off");
}

/// In the editor: a looping system keeps the Scene view drawing; with the PKG Manager tab in
/// front instead, it doesn't.
#[test]
fn particles_draw_only_where_they_show() {
    use umbara_scene::particles::ParticleSystem;
    let (mut h, dir) = editor("particles-shown");
    {
        let s = h.state_mut().scene_mut();
        let e = s.spawn("Sparks", None);
        s.insert(e, ParticleSystem::default());
    }
    frames(&mut h, 4);
    let at_once = |h: &H| {
        h.output()
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| v.repaint_delay.is_zero())
    };
    assert!(at_once(&h), "shown: frame after frame");
    h.state_mut().packages_tab = true;
    h.state_mut().center = Center::Packages;
    frames(&mut h, 4);
    assert!(!at_once(&h), "{:?}", h.ctx.repaint_causes());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The project's settings, read once and kept: as read afresh from their file, and read again
/// when it changes.
#[test]
fn settings_kept_are_as_read_from_their_file() {
    use umbara_scene::settings::{GraphicsSettings, PhysicsSettings};
    let (mut h, dir) = editor("settings-kept");
    let app = h.state_mut();
    let read = |app: &mut App, physics: bool| -> String {
        let guid = app.project.as_ref().map_or_else(String::new, |p| {
            if physics {
                p.settings.physics.clone()
            } else {
                p.settings.graphics.clone()
            }
        });
        let path = app.db.path(&guid).map(Path::to_owned).unwrap_or_default();
        std::fs::read_to_string(path).unwrap_or_default()
    };
    let graphics = GraphicsSettings::from_ron(&read(app, false)).unwrap_or_default();
    let physics = PhysicsSettings::from_ron(&read(app, true)).unwrap_or_default();
    for _ in 0..3 {
        assert_eq!(app.graphics_settings(), graphics);
        assert_eq!(app.physics_settings(), physics);
    }
    // The physics file edited: read again.
    let guid = app
        .project
        .as_ref()
        .map_or_else(String::new, |p| p.settings.physics.clone());
    let path = app.db.path(&guid).map(Path::to_owned).unwrap_or_default();
    let changed = PhysicsSettings {
        gravity: Vec3::new(0.0, -3.0, 0.0),
        ..physics.clone()
    };
    let _ = std::fs::write(&path, changed.to_ron());
    app.cache.invalidate(&[guid]);
    assert_eq!(app.physics_settings(), changed);
    assert_eq!(app.graphics_settings(), graphics);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A material thumbnail's version, kept between frames, is the one worked out afresh, and
/// changes with the material's file.
#[test]
fn kept_thumbnail_versions_are_as_worked_out_afresh() {
    let (mut h, dir) = editor("thumb-version");
    let mat = dir.join("Test/Assets/Materials/Red.umat");
    let _ = std::fs::write(&mat, crate::asset_inspector::new_material_text());
    let app = h.state_mut();
    app.refresh_assets();
    let guid = app.db.guid(&mat).map(str::to_owned).unwrap_or_default();
    assert!(!guid.is_empty());
    let fresh = |app: &mut App, stamp: u64| {
        thumb_version(&mut app.cache, &app.db, &guid, AssetKind::Material, stamp)
    };
    let first = fresh(app, 1);
    assert_eq!(fresh(app, 1), first, "the same each time");
    // Through the editor's frames: what it keeps is what's worked out afresh.
    app.browser.wanted = vec![mat.clone()];
    let stamp = |app: &App| {
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        app.db.get(&guid).and_then(|a| a.modified).hash(&mut s);
        s.finish()
    };
    let app = h.state_mut();
    if let Some(gpu) = crate::viewport::tests::test_gpu() {
        app.gpu = Some(gpu);
        let ctx = egui::Context::default();
        for _ in 0..2 {
            app.browser.wanted = vec![mat.clone()];
            let mut out = ctx.run_ui(Default::default(), |ui| app.update_thumbnails(ui.ctx()));
            out.textures_delta.clear();
            let s = stamp(app);
            assert_eq!(
                app.thumb_versions.get(&mat).map(|v| v.2),
                Some(fresh(app, s))
            );
        }
    }
    assert_ne!(fresh(app, 2), first, "another file stamp");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A prefab with nothing to show (no mesh) gets no thumbnail and isn't tried again frame
/// after frame: no frames are asked for it.
#[test]
fn thumbnails_that_cant_be_made_are_not_tried_again() {
    let (mut h, dir) = editor("thumb-never");
    let Some(gpu) = crate::viewport::tests::test_gpu() else {
        let _ = std::fs::remove_dir_all(&dir);
        return; // No GPU here.
    };
    let empty = dir.join("Test/Assets/Empty.uprefab");
    let mut s = Scene::new("Empty");
    s.spawn("Nothing", None);
    let _ = std::fs::write(&empty, s.to_ron().unwrap_or_default());
    let ctx = egui::Context::default();
    let app = h.state_mut();
    app.gpu = Some(gpu);
    app.refresh_assets();
    let mut asked = || {
        let app = h.state_mut();
        app.browser.wanted = vec![empty.clone()];
        let mut out = ctx.run_ui(Default::default(), |ui| app.update_thumbnails(ui.ctx()));
        out.textures_delta.clear();
        out.viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| v.repaint_delay < Duration::from_secs(1))
    };
    // The first frames of a new context ask for more on their own.
    for _ in 0..3 {
        let _ = asked();
    }
    assert!(!asked(), "not tried again");
    assert!(h.state().thumb_never.contains_key(&empty));
    assert!(!h.state().browser.thumbs.contains_key(&empty));
    let _ = std::fs::remove_dir_all(&dir);
}

/// While a dialog is open (About, Save changes?), the keys are its: Delete doesn't delete the
/// selection behind it. Once it's closed, Delete deletes again.
#[test]
fn shortcuts_wait_behind_a_dialog() {
    let (mut h, dir) = editor("modal-keys");
    assert!(h.state_mut().select("Cube"));
    for open in [
        |app: &mut App| app.about = true,
        |app: &mut App| app.pending = Some(Pending::NewScene),
    ] {
        open(h.state_mut());
        frames(&mut h, 2);
        h.key_press(egui::Key::Delete);
        frames(&mut h, 2);
        assert!(
            h.state().scene.find("Cube").is_some(),
            "kept behind the dialog"
        );
        h.state_mut().about = false;
        h.state_mut().pending = None;
    }
    frames(&mut h, 2);
    h.key_press(egui::Key::Delete);
    frames(&mut h, 2);
    assert!(
        h.state().scene.find("Cube").is_none(),
        "deleted with no dialog"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Keys pressed to record a shortcut in Preferences are only recorded: Delete doesn't delete
/// the selection. Ctrl+C, which the window sends as Copy, can be recorded too.
#[test]
fn recording_a_shortcut_runs_nothing() {
    let (mut h, dir) = editor("record-keys");
    assert!(h.state_mut().select("Cube"));
    h.state_mut().prefs_window.open = true;
    h.state_mut().prefs_window.record(Command::Frame);
    frames(&mut h, 2);
    h.key_press(egui::Key::Delete);
    frames(&mut h, 2);
    assert!(h.state().scene.find("Cube").is_some(), "not deleted");
    let keys = |h: &H| h.state().prefs.keymap().get(Command::Frame);
    assert_eq!(keys(&h), crate::shortcuts::Keys::parse("Del"), "recorded");
    h.state_mut().prefs_window.record(Command::Frame);
    frames(&mut h, 2);
    h.event_modifiers(egui::Event::Copy, egui::Modifiers::COMMAND);
    frames(&mut h, 2);
    assert_eq!(
        keys(&h),
        crate::shortcuts::Keys::parse("Ctrl+C"),
        "Ctrl+C recorded"
    );
    assert!(h.state().clipboard.is_none(), "nothing copied");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A navmesh bakes on a thread of its own: Bake returns at once, the editor drawing its
/// frames while it runs, and once it's done the scene points at the bake (undoably).
/// Cancelled, or with another scene opened meanwhile, nothing it made is put in a scene.
#[test]
fn navmesh_bakes_run_beside_the_editor() {
    let (mut h, dir) = editor("bake-nav");
    let nav = |h: &H| h.state().scene.settings.navigation.data.guid().to_owned();
    let wait = |h: &mut H| {
        for _ in 0..1000 {
            if h.state().bake_jobs.is_empty() {
                return;
            }
            frames(h, 1);
            std::thread::sleep(Duration::from_millis(5));
        }
        unreachable!("the bake ends");
    };
    let started = h.state_mut().bake_navmesh();
    assert!(started.is_ok(), "{started:?}");
    assert!(nav(&h).is_empty(), "not baked as Bake returns");
    assert!(h.state().bake_progress(BakeKind::Navigation).is_some());
    wait(&mut h);
    assert!(!nav(&h).is_empty(), "the scene points at the bake");
    assert!(
        matches!(h.state().navigation.last, Some(Ok(_))),
        "{:?}",
        h.state().navigation.last
    );
    let label = h
        .state()
        .history()
        .undo_actions()
        .last()
        .map(|a| a.label.clone());
    assert_eq!(label.as_deref(), Some("Bake Navigation"));
    h.state_mut().undo();
    assert!(nav(&h).is_empty(), "undone");
    // Cancelled: the scene is left as it is.
    assert!(h.state_mut().bake_navmesh().is_ok());
    h.state_mut().cancel_bake(BakeKind::Navigation);
    wait(&mut h);
    assert!(nav(&h).is_empty(), "cancelled");
    assert_eq!(h.state().navigation.last, Some(Err("Cancelled".to_owned())));
    // Another scene opened: the bake stops, put in neither.
    let main = dir.join("Test/Assets/Scenes/Main.uscene");
    assert!(h.state_mut().bake_navmesh().is_ok());
    h.state_mut().new_scene();
    assert!(h.state().bake_jobs.is_empty(), "stopped");
    frames(&mut h, 2);
    assert!(nav(&h).is_empty());
    h.state_mut().load_scene(&main);
    assert!(nav(&h).is_empty(), "nor its own scene");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Occlusion culling bakes with the editor's GPU on a thread of its own, put in the scene
/// once it's done, as the navmesh does.
#[test]
fn occlusion_bakes_run_beside_the_editor() {
    let (mut h, dir) = editor("bake-occlusion");
    let Some(gpu) = crate::viewport::tests::test_gpu() else {
        let _ = std::fs::remove_dir_all(&dir);
        return; // No GPU here.
    };
    h.state_mut().gpu = Some(gpu);
    for name in ["Cube", "Ground"] {
        let e = entity(&h, name);
        h.state_mut()
            .scene_mut()
            .set_statics(e, umbara_scene::components::StaticFlags::ALL);
    }
    frames(&mut h, 2);
    let occ = |h: &H| h.state().scene.settings.occlusion.data.guid().to_owned();
    let started = h.state_mut().bake_occlusion();
    assert!(started.is_ok(), "{started:?}");
    assert!(occ(&h).is_empty(), "not baked as Bake returns");
    // A GPU with no hardware behind it takes many seconds (and frames drawn as fast as they
    // come, without a window to wait for, would only queue up before it).
    let since = Instant::now();
    let baking = |h: &H| {
        h.state()
            .bake_jobs
            .iter()
            .any(|j| j.thread.as_ref().is_some_and(|t| !t.is_finished()))
    };
    while baking(&h) && since.elapsed() < Duration::from_secs(300) {
        std::thread::sleep(Duration::from_millis(50));
    }
    frames(&mut h, 2);
    assert!(
        matches!(h.state().occlusion.last, Some(Ok(_))),
        "{:?}",
        h.state().occlusion.last
    );
    assert!(!occ(&h).is_empty(), "the scene points at the bake");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What uses an asset includes terrains (their layers' pictures, in the data's binary
/// header) and the open scene's settings (its sky's picture), saved or not: deleting it asks
/// first.
#[test]
fn references_include_terrain_layers_and_the_open_scenes_sky() {
    use umbara_scene::components::TextureRef;
    use umbara_scene::terrain::{TerrainData, TerrainLayer};
    let (mut h, dir) = editor("refs");
    let assets = dir.join("Test/Assets");
    let (ground, sky) = (assets.join("Ground.png"), assets.join("Sky.png"));
    let _ = std::fs::write(&ground, b"not really");
    let _ = std::fs::write(&sky, b"not really");
    h.state_mut().refresh_assets_now(false);
    let guid = |h: &H, p: &Path| h.state().db.guid(p).unwrap_or_default().to_owned();
    let (ground_guid, sky_guid) = (guid(&h, &ground), guid(&h, &sky));
    let mut terrain = TerrainData::new(17, Vec3::splat(10.0), 16);
    terrain.layers.push(TerrainLayer {
        texture: TextureRef::new(ground_guid),
        ..TerrainLayer::default()
    });
    let field = assets.join("Field.uterrain");
    let _ = std::fs::write(&field, terrain.to_bytes());
    h.state_mut().refresh_assets_now(false);
    h.state_mut().scene.settings.lighting.hdri = TextureRef::new(sky_guid);
    let found = h.state().find_references(&ground, true);
    assert_eq!(found.assets, [field]);
    let found = h.state().find_references(&sky, true);
    let scene = h.state().scene_path.clone();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(scene.is_some());
    assert_eq!(found.assets, scene.into_iter().collect::<Vec<_>>());
}
