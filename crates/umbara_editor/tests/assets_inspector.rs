//! Assets inspected and dragged as a person would: a material's and a physics material's
//! values typed in (their files written, undoably); a texture's import settings; a prefab
//! and a material dragged from the Project panel into the Scene view; the Scene view's
//! camera turned and panned; an animation keyed in the Animation panel.

mod common;

use std::path::Path;

use common::*;
use egui::{Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;

/// An item of the Project panel's file area (not the folder tree, not the Inspector).
fn project_item(h: &H, label: &str) -> egui::Pos2 {
    let inspector = h.state().inspector_rect();
    h.query_all_by_label(label)
        .map(|n| n.rect().center())
        .filter(|p| p.x > 280.0 && !inspector.is_some_and(|r| r.contains(*p)))
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!("no {label} in the Project panel"))
}

/// Types `text` into the value field of the Inspector row `label`.
fn type_in_row(h: &mut H, label: &str, text: &str) {
    let row = in_inspector(h, label);
    let r = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    click(h, egui::pos2(r.left() + r.width() * 0.6, row.y));
    keys(h, Modifiers::COMMAND, Key::A);
    type_text(h, text);
    press(h, Key::Enter);
}

/// A material's Smoothness set in the Inspector is written to its file; undo writes the
/// file back.
#[test]
fn material_values_are_set_in_the_inspector() {
    let (mut h, dir) = editor("material-edit");
    let file = root(&dir).join("Assets/Stone.umat");
    let text = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    let _ = std::fs::write(&file, text);
    ctrl(&mut h, Key::R);
    let p = project_item(&h, "Stone.umat");
    click(&mut h, p);
    let smoothness = |p: &Path| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| umbara_assets::MaterialData::from_ron(&t).ok())
            .and_then(|m| {
                m.properties.get("smoothness").and_then(|v| match v {
                    umbara_assets::shader::PropertyValue::Float(f) => Some(*f),
                    _ => None,
                })
            })
    };
    let before = smoothness(&file);
    // A slider: a click on it sets the value there.
    let row = in_inspector(&h, "Smoothness");
    let r = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    click(&mut h, egui::pos2(r.left() + r.width() * 0.6, row.y));
    let now = smoothness(&file);
    assert!(
        now.is_some() && now != before,
        "written: {before:?} → {now:?}"
    );
    h.event(egui::Event::PointerMoved(point(100.0, 400.0)));
    ctrl(&mut h, Key::Z);
    assert_eq!(smoothness(&file), before, "undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// A right-click on a material's header (selected in the Project panel, or under an entity's
/// components) offers to show it in the Project panel and in the system's file manager.
#[test]
fn material_headers_show_where_the_material_is() {
    use umbara_scene::components::{MaterialRef, MeshRenderer};
    let (mut h, dir) = editor("material-locate");
    let file = root(&dir).join("Assets/Stone.umat");
    let text = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    let _ = std::fs::write(&file, text);
    ctrl(&mut h, Key::R);
    let Some(guid) = h.state_mut().import(&file) else {
        unreachable!("an asset");
    };
    // Selected as an asset: its header (its file's name).
    let p = project_item(&h, "Stone.umat");
    click(&mut h, p);
    let header = in_inspector(&h, "Stone.umat");
    right_click(&mut h, header);
    assert!(
        h.query_by_label("Show in Explorer").is_some()
            || h.query_by_label("Reveal in Finder").is_some()
            || h.query_by_label("Open Containing Folder").is_some()
    );
    press(&mut h, Key::Escape);
    // On the Cube: its material's block, under its components.
    let Some(cube) = h.state().scene().find("Cube") else {
        unreachable!("the default scene has a cube");
    };
    let scene = h.state_mut().scene_mut();
    if let Some(mut mr) = scene.get::<MeshRenderer>(cube) {
        mr.material = MaterialRef::new(guid.clone());
        scene.insert(cube, mr);
    }
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    assert_ne!(
        h.state().project_selected(),
        None,
        "the material was selected"
    );
    let header = in_inspector(&h, "Stone");
    right_click(&mut h, header);
    // The menu's entry (the material field's button says the same): where it opened.
    let Some(show) = h
        .query_all_by_label("Show in Project")
        .map(|n| n.rect().center())
        .filter(|p| p.y >= header.y)
        .min_by(|a, b| a.distance(header).total_cmp(&b.distance(header)))
    else {
        unreachable!("the menu offers it");
    };
    click(&mut h, show);
    frames(&mut h, 1);
    assert_eq!(
        h.state().project_selected(),
        Some(file.as_path()),
        "shown in the Project panel"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A shader with a property named as one of the material's own fields (`tiling`): both rows
/// show, each its own (they don't share a widget).
#[test]
fn shader_properties_named_as_material_fields_keep_their_own_rows() {
    let (mut h, dir) = editor("material-tiling");
    let assets = root(&dir).join("Assets");
    let shader = assets.join("Tiled.ushader");
    let _ = std::fs::write(
        &shader,
        "shader \"Test/Tiled\" { lighting: lit }
properties { tiling: Float = 3, }
         fn surface(in: SurfaceInput) -> Surface { return default_surface(); }
",
    );
    ctrl(&mut h, Key::R);
    let meta = std::fs::read_to_string(assets.join("Tiled.ushader.meta")).unwrap_or_default();
    let guid = meta.split('"').nth(1).unwrap_or_default().to_owned();
    assert_eq!(guid.len(), 32, "{meta}");
    let _ = std::fs::write(assets.join("Tiled.umat"), format!("(shader: \"{guid}\")"));
    ctrl(&mut h, Key::R);
    let p = project_item(&h, "Tiled.umat");
    click(&mut h, p);
    frames(&mut h, 2);
    let inspector = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    let rows = h
        .query_all_by_label("Tiling")
        .filter(|n| inspector.contains(n.rect().center()))
        .count();
    assert_eq!(rows, 2, "the shader's and the material's");
    let _ = std::fs::remove_dir_all(dir);
}

/// A physics material's Bounciness typed in is written to its file.
#[test]
fn physics_materials_are_edited_in_the_inspector() {
    let (mut h, dir) = editor("physics-material");
    let file = root(&dir).join("Assets/Rubber.uphysmat");
    let _ = std::fs::write(&file, "()");
    ctrl(&mut h, Key::R);
    let p = project_item(&h, "Rubber.uphysmat");
    click(&mut h, p);
    type_in_row(&mut h, "Bounciness", "0.9");
    let m = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| umbara_scene::components::PhysicsMaterial::from_ron(&t).ok());
    assert_eq!(m.map(|m| m.bounciness), Some(0.9));
    let _ = std::fs::remove_dir_all(dir);
}

/// A synth shows what scripts can move and fire in it; a broken one, what's wrong.
#[test]
fn synths_show_their_parameters_and_events() {
    let (mut h, dir) = editor("synth");
    let file = root(&dir).join("Assets/Engine.usynth");
    let _ = std::fs::write(&file, umbara_audio::synth::PRESETS[0].1);
    let _ = std::fs::write(
        root(&dir).join("Assets/Broken.usynth"),
        r#"Synth(nodes: [("x", Math("y"))], output: "x")"#,
    );
    ctrl(&mut h, Key::R);
    let p = project_item(&h, "Engine.usynth");
    click(&mut h, p);
    for shown in [
        "Synth",
        "rpm: 900 (0 to 10000, glides over 0.03 s)",
        "throttle: 0 (0 to 1, glides over 0.06 s)",
        "start, backfire",
        "Until it's stopped",
    ] {
        assert!(
            h.query_by_label_contains(shown).is_some(),
            "the Inspector shows {shown:?}"
        );
    }
    let p = project_item(&h, "Broken.usynth");
    click(&mut h, p);
    assert!(h.query_by_label_contains("\"y\" is neither").is_some());
    let errors = h.state().console_errors();
    assert!(errors.is_empty(), "{errors:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A texture's Mipmaps tick is kept in its .meta, once applied (as a model's settings).
#[test]
fn texture_import_settings_are_kept_in_the_meta() {
    let (mut h, dir) = editor("texture-import");
    let file = root(&dir).join("Assets/Checker.png");
    let mut img = image::RgbaImage::new(8, 8);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = if (x + y) % 2 == 0 {
            image::Rgba([255, 255, 255, 255])
        } else {
            image::Rgba([0, 0, 0, 255])
        };
    }
    let _ = img.save(&file);
    ctrl(&mut h, Key::R);
    let p = project_item(&h, "Checker.png");
    click(&mut h, p);
    let meta = || std::fs::read_to_string(umbara_assets::meta_path(&file)).unwrap_or_default();
    let had = meta().contains("mipmaps = false");
    let p = in_inspector(&h, "Mipmaps");
    let r = h.state().inspector_rect().unwrap_or_else(|| unreachable!());
    // Its tick: at the start of the value column.
    let column = egui::pos2(p.x + (p.x - r.left()) + 12.0, p.y);
    click(&mut h, column);
    assert_eq!(
        meta().contains("mipmaps = false"),
        had,
        "waits for Apply: {}",
        meta()
    );
    click_label(&mut h, "Apply");
    assert_ne!(meta().contains("mipmaps = false"), had, "{}", meta());
    let _ = std::fs::remove_dir_all(dir);
}

/// A prefab dragged from the Project panel into the Scene view is placed where it's let go
/// (one undo takes it away); a material dragged onto the Cube becomes the Cube's.
#[test]
fn assets_are_dragged_into_the_scene_view() {
    use umbara_scene::components::MeshRenderer;
    let (mut h, dir) = editor("drag-into-view");
    let Some(prefab) = h.state_mut().make_prefab("Cube") else {
        unreachable!()
    };
    frames(&mut h, 2);
    let instances = |h: &H| {
        let s = h.state().scene();
        s.walk()
            .into_iter()
            .filter(|&e| s.name(e).starts_with("Cube"))
            .count()
    };
    let before = instances(&h);
    let name = prefab
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let from = project_item(&h, &name);
    let to = on_screen(&h, glam::Vec3::new(3.0, 0.0, 2.0));
    drag_with(&mut h, from, to, 20, Modifiers::NONE);
    frames(&mut h, 3);
    assert_eq!(instances(&h), before + 1, "placed");
    ctrl(&mut h, Key::Z);
    assert_eq!(instances(&h), before, "undone");

    let file = root(&dir).join("Assets/Red.umat");
    let text = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    let _ = std::fs::write(&file, text);
    ctrl(&mut h, Key::R);
    let from = project_item(&h, "Red.umat");
    let cube = h
        .state()
        .scene()
        .find("Cube")
        .unwrap_or_else(|| unreachable!());
    let to = on_screen(&h, position(&h, "Cube"));
    drag_with(&mut h, from, to, 20, Modifiers::NONE);
    frames(&mut h, 3);
    let guid = std::fs::read_to_string(umbara_assets::meta_path(&file))
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("guid = ")
                    .map(|g| g.trim_matches('"').to_owned())
            })
        })
        .unwrap_or_default();
    let material = h
        .state()
        .scene()
        .get::<MeshRenderer>(cube)
        .map(|m| m.material.0);
    assert_eq!(material, Some(guid));
    let _ = std::fs::remove_dir_all(dir);
}

/// Alt+drag turns the Scene view's camera round what it looks at; a middle-button drag pans
/// it; the right button held with W flies it forward.
#[test]
fn the_scene_camera_turns_pans_and_flies() {
    let (mut h, dir) = editor("camera");
    let c = on_screen(&h, position(&h, "Cube")) + vec2(150.0, 0.0);
    let before = h.state().scene_view_camera();
    drag_with(&mut h, c, c + vec2(80.0, 0.0), 8, Modifiers::ALT);
    let turned = h.state().scene_view_camera();
    assert!((turned.yaw - before.yaw).abs() > 0.05, "turned");
    assert_eq!(turned.pivot, before.pivot, "round the same point");

    drag_button(&mut h, c, c + vec2(60.0, 40.0), egui::PointerButton::Middle);
    let panned = h.state().scene_view_camera();
    assert!(panned.pivot.distance(turned.pivot) > 0.05, "panned");
    assert_eq!(panned.yaw, turned.yaw);

    // Flying: the right button held, W pressed.
    h.event(egui::Event::PointerMoved(c));
    h.event(egui::Event::PointerButton {
        pos: c,
        button: egui::PointerButton::Secondary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    frames(&mut h, 2);
    // Past the drag threshold: flying.
    h.event(egui::Event::PointerMoved(c + vec2(12.0, 0.0)));
    frames(&mut h, 2);
    h.event(egui::Event::Key {
        key: Key::W,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    frames(&mut h, 20);
    h.event(egui::Event::Key {
        key: Key::W,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    });
    h.event(egui::Event::PointerButton {
        pos: c,
        button: egui::PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    frames(&mut h, 2);
    let flown = h.state().scene_view_camera();
    assert!(flown.pivot.distance(panned.pivot) > 0.05, "flew");
    let _ = std::fs::remove_dir_all(dir);
}

/// The Animation panel: a clip made for the Cube; its position added as a track (keyed at
/// the start); the clip saved with it.
#[test]
fn animation_tracks_are_added_and_keyed() {
    let (mut h, dir) = editor("timeline");
    assert!(h.state_mut().select("Cube"));
    h.state_mut().open_animation_tab();
    frames(&mut h, 3);
    click_label(&mut h, "Create Animation");
    frames(&mut h, 3);
    let file = root(&dir).join("Assets/Animations/Cube.uanim");
    let tracks = |p: &Path| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| umbara_scene::animation::AnimationClip::from_ron(&t).ok())
            .map_or(0, |c| c.tracks.len())
    };
    assert_eq!(tracks(&file), 0);
    let before: Vec<egui::Pos2> = positions(&h, "position");
    click_label(&mut h, "Add Property");
    let item = h
        .query_all_by_label_contains("position")
        .map(|n| n.rect().center())
        .find(|p| !before.iter().any(|b| b.distance(*p) < 1.0))
        .unwrap_or_else(|| unreachable!("the Cube's position is offered"));
    click(&mut h, item);
    frames(&mut h, 3);
    assert_eq!(tracks(&file), 1, "a track, saved");
    click_label(&mut h, "Key");
    frames(&mut h, 2);
    assert_eq!(tracks(&file), 1);
    let _ = std::fs::remove_dir_all(dir);
}
